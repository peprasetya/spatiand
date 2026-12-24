#!/usr/bin/env python3
"""A host application's sound on the device, and the device's microphone in an application on the host,
as they are really heard: the gaps in them, how much is missing, and how late they are.

    tools/remote-sound-e2e.py <folder of the programs> [sound] [voice] [graph] [away] [sizes] [display] [lent] [--links cable,wireless,stalls]
                              [--seconds 20] [--late MS] [--film] [--show] [--keep] [--old <folder>]

The folder holds `spatiand` (the room) and `spatiand-host`, of a debug or a release build: here
`target/debug`, on the Deck `target/release` of the tree its session runs from. Without `sound`,
`voice` or `graph` it measures the first two, over those three links, in five and a half minutes;
`sound --links cable` takes 40 seconds, and `graph`, which has no link but once, three minutes.

**Nobody's sound, home, host or room is touched**, and nothing here can be heard. It runs in a sandbox
(bwrap) with process numbers, a network, a /tmp, a /dev and a /run of its own -- so no sound card, no
PipeWire, no bus, no headset and no controller of this computer's is in reach, nor a host or a room that
runs already -- with the user's home hidden and all else of the disk read-only. In it are two computers,
each with a home, a runtime folder and a PipeWire and WirePlumber of its own:

    the host     spatiand-host with a made-up catalogue: an application that plays a tone, and three
                 that record the microphone as applications do (one asks for nothing, one for 10 ms at
                 a time, one for 1024 samples)
    the device   the headless room (no glasses, no input devices), paired with that host; its sound
                 output is a recorder, its microphone the tone. The application has no window, so its
                 sound goes to that output as it is, and not by way of the room's placing

The tone's loudness changes every 100 ms after a pattern that does not repeat itself. A gap is where
there is no tone in what was heard; how late it is, is how far the pattern lies behind the one that was
played, by the clock both share. The two computers are joined by one of these links, by name:

    cable      nothing is late
    wireless   each datagram is late by 4.5 ms on average on the way the sound goes (as the round trips
               over Wi-Fi in docs/remote.md differ), and by 1 ms the other way, in the order sent
    stalls     the same, and every three seconds nothing passes for 250 ms, then all of it at once
    scans      the same, for 100 ms: a radio that looks for other networks (only if asked for)

What it prints, a row for each link:

    sound      five seconds of the tone, three of nothing at all, as between two films, and the tone again
               for --seconds: the gaps in either, and how much later it is heard than it is played. With
               --film a window beside it changes with every frame, some 20 Mbit/s of pictures; with --late the
               device's PipeWire stands still for so long as the sound begins, whose stream is made that much later
    voice      --seconds of the microphone in each of the three that record it: how long after it began
               to record it is there, the gaps in its first second, in which it begins, and after it, how
               much later it is heard than it was spoken; and what is heard before it of the last recording

    away       a host's window put away in the room (its control socket's `hide`), with a film playing in it
               and the film's own sound: what the link carries towards the device, and the host's, the room's
               and the film's share of a core, on show and away; what the host said it sent meanwhile; whether
               the film was told `suspended`, and that it is not when back; its sound's gaps while away; and,
               five times, how long after it is shown again the room has its next picture (0.1 s at most on
               the cable). Then the sizes: the keys given to a second window and back, and away and back --
               the film, of a size of its own, is asked for no other -- and resized by the handles (`size`),
               also put away and back at once before its pictures of that size came: it ends at the size
               asked. Then the sessions: the one that had it away gone, a new one, and another device
               taking over. With --old, a folder of a room and a host built before `ClientMessage::Away`:
               that host with this room (the before: nothing said, everything sent) and that room with this
               host (nothing said, its windows sent as before). Four minutes a link.

    sizes      a host's window at sizes a video codec pads its pictures from: one of its own odd size
               (1001x601), and one resized by the handles to 1000x600, to 1001x601 (asked even, as a host
               asks) and to 1366x768. The size each is in the room, which is the window's own; and what its
               application is told as the keys come and go and it is put away and back: no other. Half a
               minute a link

    display    the host's own X server: whether its lock and its socket (/tmp/.X<n>-lock, /tmp/.X11-unix/X<n>) go
               as the host ends, and whether it leaves alone a number on which somebody listens and which has
               no lock, as a desktop's X server started with -displayfd leaves none. It has no link, and
               takes some seconds

    lent       a host that starts before its account may use the GPU, as one that the login itself starts does,
               and then may: what it says it can do, what `--check` says of it, and whether it shows its
               applications then, as the same process. The GPU's node is a file here that may not be
               opened, and then a link to the real one. No link to a device; some seconds

    graph      how long after the device has an output, which it had not as an application began to play,
               that is heard; how long after somebody took the host's microphone out of the graph it is
               there again; and what the host does with that graph: how long after an application there began
               to record the session is asked for the microphone, twenty times; how often each thread of
               the host was woken in 30 s while nothing changes, and how many programs and threads were
               started in all; the same with no PipeWire there; and how long after PipeWire is back, its
               socket held meanwhile or not, the microphone is in the graph, the application that plays
               into its sink again, and the session asked for a recording's sake

How late it is, is told where no stall was, and after each by itself. Then it says what is NOT as it
should be (LIMITS below; docs/remote.md has what was measured on deepmagpie, under "It crackled after a
pause" and "the voice is kept a little ahead"). --show adds how late it was every quarter of a second,
and what the two programs' logs say of sound. It exits 0 if all is as it should be, 1 if something is
not, and 2 if it could not measure, and says why.

**What it needs**: Linux with bwrap (on SteamOS it is there, Flatpak's), Python 3.10, and PipeWire's own
programs: pipewire, wireplumber, pw-cat, pw-record, pw-link; and a graphics node (/dev/dri), without which
the room does not start. Nothing is installed: what is missing is named, and nothing is started. A
program that is built against Spatiand's FFmpeg finds it as it does otherwise (LD_LIBRARY_PATH is
passed on). It is a matter of milliseconds: on a computer that is busy building, a gap may be the
computer's own.

**Its bounds**: all it starts runs under one memory limit of 4 GB (`systemd-run --user --scope`; where
that is not there it says so and goes on without), ends with it, however it is ended, and is known by
the sandbox's own process numbers: nothing outside is ever looked for, let alone ended. While it
measures it writes nothing to a disk, whose slowness would be heard: its logs and what was heard, a few
megabytes, are in the sandbox's own memory. --keep puts them into a folder of this run's
(tools/scratch_dir.py: on the share here, the temporary folder on another computer, or
$SPATIAND_SCRATCH), as does a row that is not as it should be, and it says which; otherwise that folder
is removed, also when this is ended in the middle (but not by SIGKILL, which nobody sees coming).
"""
import argparse, array, contextlib, glob, json, math, os, random, shutil, signal, socket, struct, subprocess, sys, tempfile, time

HERE = os.path.dirname(os.path.realpath(__file__))
sys.path.insert(0, HERE)
from scratch_dir import done, scratch  # noqa: E402  (a rig's files go on disk, not in /tmp's memory)

ME = os.path.join(HERE, os.path.basename(__file__))
MEMORY = 4  # GB, for all of it together
RATE = 48000
# How late a datagram is on average, on the way the sound goes and the other way (ms), and how often
# nothing passes (s) and for how long (ms).
LINKS = {"cable": (0, 0, 0, 0), "wireless": (4.5, 1, 0, 0), "stalls": (4.5, 1, 3, 250), "scans": (4.5, 1, 3, 100)}
RECORDS = {"by itself": [], "10 ms": ["--latency", "10ms"], "1024": ["--latency", "1024"]}
PAUSE_AT, PAUSE = 5, 3  # s: the application's tone is there for so long, and then away for so long
# The most of it that may be missing (%, beside what a link's stalls themselves keep), and the latest it may be (ms).
# (A recording now and then begins with more of the voice in hand than it needs, as much as the host allows, and stays
# so: 113 ms on the cable where 80 are usual.)
LIMITS = {("sound", "cable"): (0.5, 110), ("sound", "wireless"): (1.5, 130), ("sound", "stalls"): (1.5, 180), ("sound", "scans"): (1.5, 180),
          ("voice", "cable"): (0.5, 120), ("voice", "wireless"): (1.5, 130), ("voice", "stalls"): (3, 150), ("voice", "scans"): (3, 150)}
# And of a recording: what may be missing of its first second, and be heard of the one before it (ms).
FIRST, LEFT = {"cable": 25, "wireless": 45}, 20
PORT, THROUGH = 54230, 54240  # the host's, and the link's, in the sandbox's own network


# --- outside: the sandbox ---

def asked(args):
    """What is to be measured, by the command line."""
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("programs", help="the folder of the programs")
    p.add_argument("what", nargs="*", help="sound, voice, graph: the first two if none is named")
    p.add_argument("--links", default="cable,wireless,stalls")
    p.add_argument("--seconds", type=int, default=20)
    p.add_argument("--late", type=int, default=0)
    p.add_argument("--old", default="", help="away: a folder of a room and a host built before it, to be mixed with these")
    for name in ("film", "show", "keep"):
        p.add_argument("--" + name, action="store_true")
    a = p.parse_intermixed_args(args)
    a.links, a.what = a.links.split(","), a.what or ["sound", "voice"]
    a.old = os.path.realpath(a.old) if a.old else ""
    for unknown in set(a.links) - set(LINKS) | set(a.what) - {"sound", "voice", "graph", "away", "sizes", "display", "lent"}:
        p.error("there is no `%s`" % unknown)
    return a


def lacking(programs):
    """What this computer or the folder has not, that this needs."""
    out = [p for p in ("bwrap", "pipewire", "wireplumber", "pw-cat", "pw-record", "pw-link") if not shutil.which(p)]
    if not any(os.access(node, os.R_OK | os.W_OK) for node in glob.glob("/dev/dri/renderD*")):
        out.append("a graphics node this user may use (/dev/dri/renderD*)")
    for name in ("spatiand", "spatiand-host"):
        path = os.path.join(programs, name)
        if not os.access(path, os.X_OK):
            out.append(path)
            continue
        libraries = subprocess.run(["ldd", path], capture_output=True, text=True).stdout.splitlines()
        out += ["%s for %s (LD_LIBRARY_PATH?)" % (l.split()[0], name) for l in libraries if "not found" in l]
    if not out and subprocess.run(["bwrap", "--unshare-all", "--ro-bind", "/", "/", "true"], capture_output=True).returncode:
        out.append("leave to make a sandbox (bwrap --unshare-all ends with an error here)")
    return out


def folders_of(programs):
    """The folders the programs come from, their libraries' too: a home is hidden, and these may be in it."""
    out = [HERE, programs] + [os.path.realpath(d) for d in os.environ.get("LD_LIBRARY_PATH", "").split(":") if d]
    for name in ("spatiand", "spatiand-host"):
        lines = subprocess.run(["ldd", os.path.join(programs, name)], capture_output=True, text=True).stdout.splitlines()
        out += [os.path.dirname(os.path.realpath(l.split("=> ")[1].split(" (")[0])) for l in lines if "=> /" in l]
    return list(dict.fromkeys(d for d in out if os.path.isdir(d) and not d.startswith(("/usr/", "/lib"))))


def limited():
    """What puts a command under the memory limit, or nothing where there is no such thing."""
    os.environ.setdefault("XDG_RUNTIME_DIR", "/run/user/%d" % os.getuid())
    under = ["systemd-run", "--user", "--scope", "-q", "-p", "MemoryMax=%dG" % MEMORY, "-p", "MemorySwapMax=0", "--"]
    try:
        if subprocess.run(under + ["true"], capture_output=True).returncode == 0:
            return under
    except OSError:
        pass
    print("no memory limit: there is no `systemd-run --user` here", flush=True)
    return []


def sealed(a):
    programs = a.programs = os.path.realpath(a.programs)
    missing = lacking(programs)
    if missing:
        print("not measured, for want of: " + "; ".join(missing))
        return 2
    ended, run = [], None

    def end(number, _):
        ended.append(number)
        if run:
            run.terminate()

    for number in (signal.SIGINT, signal.SIGTERM, signal.SIGHUP):
        signal.signal(number, end)
    work = tempfile.mkdtemp(prefix="rse-", dir=scratch("remote-sound-e2e"))
    home = os.path.realpath(os.path.expanduser("~"))
    box = ["bwrap", "--unshare-all", "--die-with-parent", "--clearenv", "--ro-bind", "/", "/", "--dev", "/dev", "--dev-bind", "/dev/dri", "/dev/dri",
           "--proc", "/proc", "--tmpfs", "/run", "--tmpfs", "/tmp", "--tmpfs", home]
    for folder in folders_of(programs) + (folders_of(a.old) if a.old else []):
        box += ["--ro-bind", folder, folder]
    box += ["--bind", work, work, "--setenv", "PATH", "/usr/bin:/bin", "--setenv", "LANG", "C.UTF-8"]
    if os.environ.get("LD_LIBRARY_PATH"):
        box += ["--setenv", "LD_LIBRARY_PATH", os.environ["LD_LIBRARY_PATH"]]
    run = subprocess.Popen(limited() + box + [sys.executable, "-I", ME, "--inside", work, json.dumps(vars(a))])
    if ended:
        run.terminate()
    code = run.wait()
    if ended or (code == 0 and not a.keep):
        done(work)
    else:
        print("its logs and what was heard:", work)
    return 128 + ended[0] if ended else code


# --- the tone, the recorders and the link: programs of their own, inside ---

def loudness(seconds, pause):
    """How loud the tone is in each tenth of a second, and never the same for longer than four."""
    draw, out = random.Random(11), []
    for _ in range(int(seconds * 10)):
        out.append(draw.choice([v for v in (9000, 18000) if out[-4:] != [v] * 4]))
    if pause:
        out[PAUSE_AT * 10:PAUSE_AT * 10] = [0] * (PAUSE * 10)
    return out


def raw(program):
    """`--raw`, where PipeWire's programs have it (from 1.4 on)."""
    return ["--raw"] if subprocess.run([program, "--raw", "--version"], capture_output=True).returncode == 0 else []


def play(seconds, pause, properties):
    """The tone, played by a `pw-cat` that is this process: 1 kHz, a tenth of a second at a time."""
    out, into = os.pipe()
    if os.fork() == 0:
        os.close(out)
        tenth = {v: array.array("h", [int(v * math.sin(2 * math.pi * i / 48)) for i in range(48)] * 100).tobytes() for v in (0, 9000, 18000)}
        try:
            for v in loudness(seconds, pause):
                os.write(into, tenth[v])  # (a pipe takes less than its size whole)
        except BrokenPipeError:
            pass
        os._exit(0)
    os.close(into)
    os.dup2(out, 0)
    os.execvp("pw-cat", ["pw-cat", "--playback", *raw("pw-cat"), "--format", "s16", "--rate", str(RATE), "--channels", "1",
                         "-P", "{ %s application.process.id = %d }" % (properties, os.getpid()), "-"])


def record(path, more):
    """Record, and write down for each block when it came and how loud each millisecond of it is."""
    with open(path + ".began", "w") as f:
        f.write(repr(time.monotonic()))
    p = subprocess.Popen(["pw-record", *raw("pw-record"), "--format", "s16", "--rate", str(RATE), "--channels", "1", *more, "-"], stdout=subprocess.PIPE)
    samples, rest = 0, b""
    with open(path, "wb", buffering=0) as f:
        while True:
            block = os.read(p.stdout.fileno(), 65536)
            if not block:
                return
            now = time.monotonic()
            rest += block
            whole = len(rest) // 96
            a = array.array("h")
            a.frombytes(rest[:whole * 96])
            rest = rest[whole * 96:]
            samples += whole * 48
            loud = array.array("H", [max(max(a[i:i + 48]), -min(a[i:i + 48])) for i in range(0, whole * 48, 48)])
            f.write(struct.pack("<dII", now, samples, whole) + loud.tobytes())


def film(title="a film", sounds="", own="1280x720"):
    """A window that changes with every frame, as a film does: 1280 by 720, or `own`, drawn beforehand, shown one after another.

    It goes on drawing whatever it is told, and writes what each configure of its window said into
    /tmp/<title>.told: when, the size, whether `suspended` and whether activated. Told another size,
    it draws at that size from then on: two pictures of it, one after the other (but not the size its
    first configure offers: it has a size of its own). Given `sounds`, a
    number of seconds, it plays the tone so long as well, from a process of its own: its sound."""
    import mmap
    if sounds and os.fork() == 0:
        play(int(sounds), False, "node.name = the-film")
    s = socket.socket(socket.AF_UNIX)
    s.connect(os.path.join(os.environ["XDG_RUNTIME_DIR"], os.environ["WAYLAND_DISPLAY"]))
    (width, height), count = map(int, own.split("x")), 24
    size = width * height * 4
    words = lambda *values: b"".join(struct.pack("<I", v) for v in values)
    text = lambda t: words(len(t) + 1) + t.encode() + b"\0" * (4 - len(t) % 4)
    held = bytearray()

    def send(to, request, body=b"", fds=()):
        message = words(to, (8 + len(body)) << 16 | request) + body
        s.sendmsg([message], [(socket.SOL_SOCKET, socket.SCM_RIGHTS, array.array("i", fds))] if fds else [])

    def events():
        while True:
            while len(held) >= 8 and len(held) >= struct.unpack_from("<I", held, 4)[0] >> 16:
                of, what = struct.unpack_from("<II", held)
                body = bytes(held[8:what >> 16])
                del held[:what >> 16]
                yield of, what & 0xffff, body
            data = s.recv(65536)
            if not data:
                return
            held.extend(data)

    # What the host offers, then a window of it: wl_compositor, wl_shm and xdg_wm_base are 4, 5 and 6.
    send(1, 1, words(2))
    send(1, 0, words(3))
    offered, came = {}, events()
    for of, event, body in came:
        if of == 3:
            break
        if of == 2 and event == 0:
            offered[body[8:8 + struct.unpack_from("<I", body, 4)[0] - 1].decode()] = struct.unpack_from("<I", body)[0]
    for i, (name, version) in enumerate((("wl_compositor", 4), ("wl_shm", 1), ("xdg_wm_base", 6))):
        send(2, 0, words(offered[name]) + text(name) + words(version, 4 + i))
    surface, window, toplevel, pool, first, frame = 7, 8, 9, 10, 11, 11 + count
    send(4, 0, words(surface))
    send(6, 2, words(window, surface))
    send(window, 1, words(toplevel))
    send(toplevel, 2, text(title))
    send(surface, 6)
    told = open("/tmp/%s.told" % title, "a", buffering=1)
    fd = os.memfd_create("film")
    os.ftruncate(fd, size * count)
    draw = random.Random(3)
    noise = bytes(draw.getrandbits(8) if i % 4 != 3 else 255 for i in range(width * 8))
    with mmap.mmap(fd, size * count) as pixels:
        for n in range(count):
            # Most of it glides; a band of it is noise that is carried along.
            glides = bytes(v for x in range(width) for v in ((x + n * 13) * 255 // (width + 400), (x * 3 + n * 40) & 255, 90, 255))
            for y in range(height):
                at = (n * 32 + y // 4 * 64) % (width * 4)
                pixels.write(glides if y > 120 else noise[at:at + width * 4])
    send(5, 0, words(pool, size * count), [fd])
    for n in range(count):
        send(pool, 0, words(first + n, n * size, width, height, width * 4, 1))

    # Pictures of another size, when one is asked: (width, height, its two buffers), made as it is.
    other, made, asked = None, [frame + 1], None

    def sized(w, h):
        pool_id, buffers = made[0], (made[0] + 1, made[0] + 2)
        made[0] += 3
        mem = os.memfd_create("film-sized")
        os.ftruncate(mem, w * h * 8)
        with mmap.mmap(mem, w * h * 8) as pixels:
            pixels.write(bytes((60, 120, 200, 255)) * (w * h) + bytes((200, 120, 60, 255)) * (w * h))
        send(5, 0, words(pool_id, w * h * 8), [mem])
        os.close(mem)
        for i, b in enumerate(buffers):
            send(pool_id, 0, words(b, i * w * h * 4, w, h, w * 4, 1))
        return (w, h, buffers)

    def show(n):
        send(surface, 3, words(frame))
        if other:
            send(surface, 1, words(other[2][n % 2], 0, 0))
            send(surface, 2, words(0, 0, other[0], other[1]))
        else:
            send(surface, 1, words(first + n % count, 0, 0))
            send(surface, 2, words(0, 0, width, height))
        send(surface, 6)

    shown, started = 0, False
    for of, event, body in came:
        if of == 6 and event == 0:
            send(6, 3, body)
        elif of == toplevel and event == 0:
            w, h, length = struct.unpack_from("<iiI", body)
            states = struct.unpack_from("<%dI" % (length // 4), body, 12)
            told.write("%f %dx%d suspended=%d activated=%d\n" % (time.monotonic(), w, h, 9 in states, 4 in states))
            # A size of its own: what the host offers before it has drawn -- its first configure's,
            # and that said again before the first picture is shown (the keys given to it as it
            # opens) -- is only an offer, and passed over; a size said after is asked.
            asked = (w, h) if w > 0 and h > 0 and shown else None
        elif of == window and event == 0:
            send(window, 4, body)
            # Drawn at the size asked, from the next picture on; at its own, 1280 by 720, else.
            if asked and asked != ((other or (width, height))[:2]):
                other = None if asked == (width, height) else sized(*asked)
            # (A second configure before the first picture's frame has come asks for nothing more.)
            if not started:
                started = True
                # Its first picture takes a while, as an application's does: whatever the host says
                # meanwhile -- the keys given to it -- comes before it has drawn at its own size.
                time.sleep(0.5)
                show(shown)
        elif of == frame:
            shown += 1
            show(shown)


def relay(stands, down, up, every, long):
    """The link: the session's datagrams, each as late as the link makes it, in the order sent. Down is to the device."""
    import heapq, select
    listen = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    listen.bind(("127.0.0.1", THROUGH))
    draw = random.Random(7)
    flows, whose = {}, {}
    waiting, count, last = [], 0, {}
    stall = time.monotonic() + every if every else None
    held = 0.0
    # What it has carried each way, in bytes, written down at most five times a second (`Rig.carried`).
    carried, written = {"down": 0, "up": 0}, 0.0
    with open(stands, "w", buffering=1) as said:
        while True:
            now = time.monotonic()
            if now - written >= 0.2:
                written = now
                with open("/tmp/carried.new", "w") as f:
                    f.write("%f %d %d\n" % (now, carried["down"], carried["up"]))
                os.replace("/tmp/carried.new", "/tmp/carried")
            if stall and now >= stall:
                held, stall = now + long, stall + every
                said.write("%f %f\n" % (now, held))
            while waiting and waiting[0][0] <= now:
                _, _, out, data, to = heapq.heappop(waiting)
                try:
                    out.sendto(data, to)
                except OSError:
                    pass  # nobody there yet, or no more
            soon = min(waiting[0][0] if waiting else now + 1, stall or now + 1) - now
            for s in select.select([listen, *whose], [], [], max(0.0, soon))[0]:
                try:
                    data, sender = s.recvfrom(65536)
                except OSError:
                    continue
                now = time.monotonic()
                if s is listen:
                    if sender not in flows:
                        flows[sender] = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
                        whose[flows[sender]] = sender
                    way, late, out, to = "up", up, flows[sender], ("127.0.0.1", PORT)
                else:
                    way, late, out, to = "down", down, listen, whose[s]
                count += 1
                carried[way] += len(data)
                last[way] = max(last.get(way, 0.0), max(now, held) + (draw.expovariate(1 / late) if late else 0.0))
                heapq.heappush(waiting, (last[way], count, out, data, to))


# --- what was heard ---

class Heard:
    """What one recorder wrote down: millisecond by millisecond, from `start` on, by the clock all of it shares."""

    def __init__(self, path):
        data, at, blocks, loud = open(path, "rb").read(), 0, [], array.array("H")
        while at + 16 <= len(data):
            when, samples, whole = struct.unpack_from("<dII", data, at)
            at += 16
            loud.frombytes(data[at:at + 2 * whole])
            at += 2 * whole
            blocks.append((when, samples))
        self.blocks = sorted({b[1] - a[1] for a, b in zip(blocks, blocks[1:])})
        # A block is had some time after its last sample was, and never before: when each was, goes by the
        # promptest of the blocks around it. While nothing plays an output stands still, and its samples with it.
        runs = [[]]
        for i, (when, samples) in enumerate(blocks):
            if i and when - blocks[i - 1][0] > (samples - blocks[i - 1][1]) / RATE + 0.1:
                runs.append([])
            runs[-1].append((when, samples))
        times, sample = [], 0
        for run in runs:
            some = [min(w - s / RATE for w, s in run[i:i + 20]) for i in range(0, len(run), 20)]
            for i, (_, samples) in enumerate(run):
                offset = min(some[max(0, i // 20 - 1):i // 20 + 2])
                while sample < samples:
                    sample += 48
                    times.append(round((offset + sample / RATE) * 1000))
        self.start = times[0] if times else 0
        self.loud = [0] * (max(times) - self.start + 1 if times else 0)
        for t, v in zip(times, loud):
            if t >= self.start:
                self.loud[t - self.start] = max(v, self.loud[t - self.start])
        # A step of the clock's by one leaves a millisecond out: it is as the one before it.
        there = set(times)
        for i in range(1, len(self.loud)):
            if i + self.start not in there and i + self.start - 1 in there:
                self.loud[i] = self.loud[i - 1]
        # Where there is a tone, and where it is the louder one, as a bit for each millisecond.
        top = sorted(v for v in self.loud if v > 200) or [1]
        middle = (top[len(top) // 10] + top[len(top) * 9 // 10]) / 2
        self.tone = [v > max(200, middle / 6) for v in self.loud]
        self.bits = (int("0" + "".join("01"[v] for v in reversed(self.tone)), 2),
                     int("0" + "".join("01"[v > max(200, middle)] for v in reversed(self.loud)), 2))


class Planned:
    """The tone as it was meant, which began at `began`."""

    def __init__(self, seconds, pause):
        levels = loudness(seconds, pause)
        self.on = int("".join(("1" if v else "0") * 100 for v in reversed(levels)), 2)
        self.high = int("".join(("1" if v > 13000 else "0") * 100 for v in reversed(levels)), 2)
        self.began = None


def behind(heard, plan, at, window, least, most):
    """How far what was heard from `at` on lies behind the plan as it began at 0: where the two agree, or None where they agree nowhere, or in two places."""
    on, high = heard
    mask = (1 << window) - 1
    on, high = on >> at & mask, high >> at & mask
    loud = on.bit_count()
    if loud < window * 0.4:
        return None
    agrees = []
    first = max(0, at - most)
    part = (1 << most - least + window) - 1
    plan_on, plan_high = plan.on >> first & part, plan.high >> first & part
    for by in range(least, most):
        k = at - by - first
        if at - by < 0:
            break
        p_on, p_high = plan_on >> k & mask, plan_high >> k & mask
        agrees.append(((on & p_on & ~(high ^ p_high)).bit_count(), -by))
    best = max(agrees, default=(0, 0))
    if best[0] < loud * 0.95 or any(abs(by - best[1]) > 60 for agree, by in agrees if agree >= loud * 0.95):
        return None
    return -best[1]


def lateness(heard, plan, begins, ends, window=1000, step=250, most=700):
    """How late it is, by the time it was heard at: [(ms, ms late)], for each stretch that is the plan's."""
    out = []
    for at in range(max(begins, heard.start), ends - window, step):
        by = behind(heard.bits, plan, at - heard.start, window, plan.began - heard.start - 50, plan.began - heard.start + most)
        if by is not None:
            out.append((at, by - (plan.began - heard.start)))
    return out


def stretches(heard, begins, ends, apart):
    """Where there is a tone: from the first to the last of it, parted where there is none for longer than `apart` ms."""
    loud = [i for i in range(max(0, begins - heard.start), min(len(heard.tone), ends - heard.start)) if heard.tone[i]]
    parts, began = [], None
    for a, b in zip([None] + loud, loud + [None]):
        if a is None or (b is not None and b - a > apart):
            if a is not None:
                parts.append((began, a + 1))
            began = b
        elif b is None:
            parts.append((began, a + 1))
    return [(a + heard.start, b + heard.start) for a, b in parts if a is not None]


def gaps(heard, begins, ends):
    out, run = [], 0
    for t in range(begins, ends):
        if heard.tone[t - heard.start]:
            if run:
                out.append((t - run, run))
            run = 0
        else:
            run += 1
    return out


def as_said(found, long):
    lost = sum(n for _, n in found)
    return "%3d gaps, %4d ms (%4.1f %%)%s" % (len(found), lost, 100 * lost / max(1, long), ", longest %d ms" % max(n for _, n in found) if found else "")


# --- inside: the two computers ---

def say(*what):
    print(*what, flush=True)


class Computer:
    """One of the two: a home, a runtime folder, a PipeWire and a WirePlumber."""

    def __init__(self, name):
        self.home, self.run = "/tmp/" + name, "/run/user/%d/%s" % (os.getuid(), name)
        self.log = self.home + ".log"
        for folder in (self.home, self.run):
            os.makedirs(folder, mode=0o700)
        self.env = dict(os.environ, HOME=self.home, XDG_RUNTIME_DIR=self.run, RUST_LOG="info")

    def start(self, *argv, log=None, **env):
        return subprocess.Popen(argv, env=dict(self.env, **env), stdin=subprocess.DEVNULL, stdout=open(log or self.home + ".pipewire.log", "a"), stderr=subprocess.STDOUT)

    def tell(self, *argv, **env):
        return subprocess.run(argv, env=dict(self.env, **env), stdin=subprocess.DEVNULL, capture_output=True, text=True).stdout

    def sound(self, settle=1.5):
        self.pipewire = self.start("pipewire")
        for _ in range(500):
            if os.path.exists(self.run + "/pipewire-0"):
                break
            time.sleep(0.02)
        self.wireplumber = self.start("wireplumber")
        time.sleep(settle)

    def silence(self):
        """Its PipeWire is stopped, as `systemctl --user stop` would."""
        for program in (self.wireplumber, self.pipewire):
            program.terminate()
            program.wait()

    def itself(self, *args):
        return self.start(sys.executable, "-I", ME, *args)


def cpu(pid):
    """A process's time on a processor so far, in seconds: nothing for one that has gone."""
    try:
        fields = open("/proc/%d/stat" % pid).read().rsplit(")", 1)[1].split()
        return (int(fields[11]) + int(fields[12])) / os.sysconf("SC_CLK_TCK")
    except (OSError, ValueError, TypeError):
        return 0.0


def pid_of(words):
    """The first process with these words in its command line (in the sandbox: all are this run's)."""
    for pid in sorted(filter(str.isdigit, os.listdir("/proc")), key=int):
        try:
            if words in open("/proc/%s/cmdline" % pid, "rb").read().decode(errors="replace").replace("\0", " "):
                return int(pid)
        except OSError:
            pass
    return None


def told(log, words, after=0, seconds=40, every=0.02):
    """Wait until these words are in a log, and say when they were."""
    until = time.time() + seconds
    while time.time() < until:
        with open(log, "rb") as f:
            f.seek(after)
            if words.encode() in f.read():
                return time.monotonic()
        time.sleep(every)
    raise SystemExit("not in %s within %d s: %s\n%s" % (log, seconds, words, open(log, errors="replace").read()[-2500:]))


class Rig:
    def __init__(self, programs, seconds, late, film, show, old=""):
        self.seconds, self.late, self.film, self.show, self.room, self.server = seconds, late, film, show, programs + "/spatiand", programs + "/spatiand-host"
        self.old = old
        self.host, self.device = Computer("host"), Computer("device")
        self.host.sound()
        self.device.sound()
        # The device's own output, and its microphone, with what an application there would hear of it.
        self.output()
        self.long = 120 + 4 * len(LINKS) * (seconds + 40)  # s: more than all of it takes
        self.device.itself("--inside-play", str(self.long), "", "media.class = Audio/Source node.name = mic node.description = Mic priority.session = 2000")
        self.mic_began = time.monotonic()
        time.sleep(0.7)
        self.device.itself("--inside-record", "/tmp/mic", "--target", "mic", "--latency", "20ms")
        # The two know each other: the device's identity is one the host's program makes, in a home of its own.
        maker = Computer("maker")
        fingerprint = lambda computer: computer.tell(self.server, "--fingerprint").split()[-1]
        mine = fingerprint(maker)
        # And a second device's, for one that takes the host over (`away`).
        second = Computer("maker2")
        self.host.tell(self.server, "--trust", fingerprint(second))
        self.second = second.home + "/.config/spatiand-host"
        os.makedirs(self.device.home + "/.config/spatiand")
        for name in ("identity.cert", "identity.key"):
            shutil.copy(maker.home + "/.config/spatiand-host/" + name, self.device.home + "/.config/spatiand/")
        self.host.tell(self.server, "--trust", mine)
        with open(self.device.home + "/.config/spatiand/prefs.toml", "w") as f:
            f.write('[[remote]]\nhost = "127.0.0.1:%d"\nfingerprint = "%s"\n' % (THROUGH, fingerprint(self.host)))
        entry = lambda name, *args: '[[app]]\nid = "%s"\nname = "%s"\nexec = "%s"\nargs = %s\n' % (name, name, sys.executable, json.dumps(["-I", ME, *args]))
        with open(self.host.home + "/.config/spatiand-host/apps.toml", "w") as f:
            f.write(entry("plays", "--inside-play", str(seconds + PAUSE_AT + 30), "pause", "node.name = the-app") + entry("film", "--inside-film"))
            # (`away`: a film with its own sound, and a second window to give the keys to.)
            f.write(entry("film-sound", "--inside-film", "a film", "900") + entry("second", "--inside-film", "second picture"))
            f.write(entry("odd", "--inside-film", "an odd one", "", "1001x601"))
            for i, more in enumerate(RECORDS.values()):
                f.write(entry("records-%d" % i, "--inside-record", "/tmp/heard", "--target", "spatiand-host.microphone", *more))
        open(self.host.log, "w").close()
        open(self.device.log, "w").close()
        self.hosting = self.host.start(self.server, "--port", str(PORT), log=self.host.log)
        told(self.host.log, "listening for a session")

    def output(self):
        self.device.itself("--inside-record", "/tmp/out", "-P", "{ media.class = Audio/Sink node.name = out }", "--latency", "10ms")

    def ask(self, line):
        """The host's own control socket, as its settings window and its command line use it."""
        with socket.socket(socket.AF_UNIX) as s:
            s.connect(self.host.run + "/spatiand-host/control")
            s.settimeout(5)
            s.sendall(line.encode() + b"\n")
            try:
                return s.recv(4096).decode().strip()
            except socket.timeout:
                return ""

    @contextlib.contextmanager
    def joined(self, link, voice, room=None):
        """The two, joined by this link, for as long as it is open: the room's process. `room` is
        another room program than this build's."""
        there, back, every, long = LINKS[link]
        down, up = (back, there) if voice else (there, back)
        r = subprocess.Popen([sys.executable, "-I", ME, "--inside-relay", "/tmp/stalls", str(down), str(up), str(every), str(long)])
        after = os.path.getsize(self.host.log)
        room = self.device.start(room or self.room, log=self.device.log, SPATIAND_BACKEND="headless", SPATIAND_HMD="null", SPATIAND_INPUT="off", XDG_CONFIG_HOME=self.device.home + "/.config")
        try:
            told(self.host.log, "session", after)
            time.sleep(3)
            yield room
        finally:
            room.terminate()
            room.wait()
            r.kill()
            r.wait()
            time.sleep(1)

    def end(self, *words):
        """End the programs with these words in their command line. All there are here, are this run's: the sandbox has process numbers of its own."""
        for pid in filter(str.isdigit, os.listdir("/proc")):
            try:
                line = open("/proc/%s/cmdline" % pid, "rb").read().decode(errors="replace").replace("\0", " ")
                if any(w in line for w in words) and int(pid) != os.getpid():
                    os.kill(int(pid), signal.SIGKILL)
            except OSError:
                pass

    def sound(self, link):
        """A row: the application's sound on the device."""
        with self.joined(link, False):
            if self.film:
                self.ask("launch film")
                time.sleep(4)
            mark, launched = os.path.getsize(self.device.log), time.monotonic()
            recorder = self.host.itself("--inside-record", "/tmp/played", "--target", "0", "-P", "{ node.name = ref }", "--latency", "10ms")
            time.sleep(0.5)
            if not self.ask("launch plays").startswith("launched"):
                raise SystemExit("the host did not start the application")
            for _ in range(400):
                if "the-app:output_FL" in self.host.tell("pw-link", "-o"):
                    break
                time.sleep(0.02)
            self.host.tell("pw-link", "the-app:output_FL", "ref:input_MONO")
            told(self.device.log, "sound from", mark, 20, 0.001)
            if self.late:
                self.device.pipewire.send_signal(signal.SIGSTOP)
                time.sleep(self.late / 1000)
                self.device.pipewire.send_signal(signal.SIGCONT)
            time.sleep(max(0, launched + 1 + PAUSE_AT + PAUSE + self.seconds - time.monotonic()))
            self.end("node.name = the-app", "node.name = ref", ME + " --inside-film")
            time.sleep(1)
            recorder.wait()
        begun, over = round(launched * 1000), round(time.monotonic() * 1000)
        plan = Planned(self.seconds + PAUSE_AT + 30, True)
        self.when(plan, Heard("/tmp/played"), begun, begun + 8000)
        out = Heard("/tmp/out")
        parts = stretches(out, begun, over, 1000)
        if len(parts) != 2:
            say("%-9s| heard in %d stretches, not 2" % (link, len(parts)))
            return False
        late = self.clear(lateness(out, plan, begun, over))
        self.seen(late)
        first, then = parts
        say("%-9s| the first %d s: %s | after the pause, in %d s: %s | later than it is played by %s" % (
            link, PAUSE_AT, as_said(gaps(out, *first), first[1] - first[0]), round((then[1] - then[0]) / 1000), as_said(gaps(out, *then), then[1] - then[0]),
            self.later([l for l in late if first[0] <= l[0] < first[1]]) + ", then " + self.later([l for l in late if l[0] >= then[0]])))
        self.stalled(late, then)
        # What was made late on purpose is to be back in time after a second.
        return self.held(("sound", link), gaps(out, *then), then, [l for l in late if not self.late or l[0] >= first[0] + 1000])

    def voice(self, link):
        """Three rows: the microphone in each application that records it."""
        good = True
        with self.joined(link, True):
            for i, name in enumerate(RECORDS):
                app, launched = "records-%d" % i, time.monotonic()
                if os.path.exists("/tmp/heard"):
                    os.remove("/tmp/heard")
                mark = os.path.getsize(self.device.log)
                if not self.ask("launch " + app).startswith("launched"):
                    raise SystemExit("the host did not start the application")
                told(self.device.log, "sending the microphone", mark, 20)
                sent = round(time.monotonic() * 1000)
                time.sleep(self.seconds + 1)
                self.end("/tmp/heard", "--target spatiand-host.microphone")
                time.sleep(1)
                begun, over = round(launched * 1000), round(time.monotonic() * 1000)
                plan = Planned(self.long, False)
                self.when(plan, Heard("/tmp/mic"), begun, over, round(self.mic_began * 1000) - 200, round(self.mic_began * 1000) + 3000)
                out = Heard("/tmp/heard")
                # What begins to be heard before the device can have said it, is left from the recording before.
                parts = stretches(out, begun, over, 5)
                old = sum(b - a for a, b in parts if a <= sent + 30)
                parts = [(a, b) for a, b in parts if a > sent + 30]
                if not parts:
                    say("%-9s| %-9s| nothing was heard" % (link, name))
                    good = False
                    continue
                first, last = parts[0][0], parts[-1][1]
                late = self.clear(lateness(out, plan, first, last))
                self.seen(late)
                say("%-9s| %-10s| there after %.1f s | its first second: %s | after that, in %d s: %s | later than on the device by %s" % (
                    link, name, (first - out.start) / 1000, as_said(gaps(out, first, first + 1000), 1000), round((last - first) / 1000 - 1), as_said(gaps(out, first + 1000, last), last - first - 1000), self.later(late)))
                if old:
                    say("%-9s|   and before it, %d ms of what the last one had not taken" % ("", old))
                if old > LEFT or sum(n for _, n in gaps(out, first, first + 1000)) > FIRST.get(link, 1000):
                    say("%-9s|   NOT as it should be: how it begins" % "")
                    good = False
                good &= self.held(("voice", link), gaps(out, first + 1000, last), (first + 1000, last), late)
        return good

    def asked(self, app="records-0"):
        """How long after an application's recording program was started the session is asked, in ms; and it is ended again."""
        mark = os.path.getsize(self.host.log)
        if os.path.exists("/tmp/heard.began"):
            os.remove("/tmp/heard.began")
        if not self.ask("launch " + app).startswith("launched"):
            raise SystemExit("the host did not start the application")
        at = told(self.host.log, "asking the session for", mark, 20, 0.001)
        began = float(open("/tmp/heard.began").read())
        time.sleep(0.5)
        self.end("/tmp/heard", "--target spatiand-host.microphone")
        told(self.host.log, "nothing here is listening any more", mark, 20)
        time.sleep(1)
        return round((at - began) * 1000)

    def idle(self, title, seconds=30):
        """How often each of the host's threads is woken with nothing changing, and what is started meanwhile."""
        pid = next(p for p in filter(str.isdigit, os.listdir("/proc")) if open("/proc/%s/cmdline" % p).read().startswith(self.server + "\0--port"))

        def woken():
            out = {}
            for task in os.listdir("/proc/%s/task" % pid):
                name = "main" if task == pid else open("/proc/%s/task/%s/comm" % (pid, task)).read().strip()
                out[name] = out.get(name, 0) + int(open("/proc/%s/task/%s/status" % (pid, task)).read().split("voluntary_ctxt_switches:", 1)[1].split()[0])
            return out

        numbered = lambda: int(open("/proc/sys/kernel/ns_last_pid").read())
        before, first = woken(), numbered()
        time.sleep(seconds)
        after, last = woken(), numbered()
        said = ", ".join("%s %d" % (name, n) for n, name in sorted(((after[t] - before.get(t, 0), t) for t in after), reverse=True) if n and name != "main")
        say("%s: in %d s %d programs and threads were started; woken, beside the host's own loop: %s" % (title, seconds, last - first, said or "nothing"))

    def back(self, title, held):
        """PipeWire is stopped under the host and an application that plays, and started again after three seconds: how long after its socket is there each is back."""
        keeper = None
        self.host.silence()
        if held:
            # As systemd does, which holds the socket and starts PipeWire as somebody asks: what connects waits.
            keeper = socket.socket(socket.AF_UNIX)
            if os.path.exists(self.host.run + "/pipewire-0"):
                os.remove(self.host.run + "/pipewire-0")
            keeper.bind(self.host.run + "/pipewire-0")
            keeper.listen(32)
        time.sleep(3)
        if held:
            fd = keeper.fileno()
            starts = "import os; os.dup2(%d, 3); os.environ['LISTEN_PID'] = str(os.getpid()); os.environ['LISTEN_FDS'] = '1'; os.execvp('pipewire', ['pipewire'])" % fd
            began = time.monotonic()
            self.host.pipewire = subprocess.Popen([sys.executable, "-I", "-c", starts], env=self.host.env, stdin=subprocess.DEVNULL, stdout=open(self.host.home + ".pipewire.log", "a"), stderr=subprocess.STDOUT, pass_fds=(fd,))
        else:
            self.host.pipewire = self.host.start("pipewire")
            while not os.path.exists(self.host.run + "/pipewire-0"):
                time.sleep(0.001)
            began = time.monotonic()
        self.host.wireplumber = self.host.start("wireplumber")
        there = {"the microphone": None, "the application's sink": None}
        names = {"the microphone": "spatiand-host.microphone", "the application's sink": "spatiand-host.plays"}
        while None in there.values() and time.monotonic() < began + 20:
            has = self.host.tell("pw-link", "-io")
            for what, name in names.items():
                if there[what] is None and name + ":" in has:
                    there[what] = time.monotonic() - began
        say("%s: %s" % (title, ", ".join("%s is back after %s" % (what, "%d ms" % (at * 1000) if at else "NOT AT ALL in 20 s") for what, at in there.items())))
        time.sleep(3)
        after = self.asked()
        say("%s: and a recording that begins then is asked for after %d ms" % (" " * len(title), after))
        if keeper:
            keeper.close()
        return None not in there.values()

    def none_yet(self):
        """An application plays while the device has no output, and one comes three seconds later."""
        with self.joined("cable", False):
            self.end("node.name = out")
            time.sleep(1)
            mark = os.path.getsize(self.device.log)
            if not self.ask("launch plays").startswith("launched"):
                raise SystemExit("the host did not start the application")
            told(self.device.log, "sound from", mark, 20)
            time.sleep(3)
            self.output()
            time.sleep(4)
            self.end("node.name = the-app")
        out, came = Heard("/tmp/out"), float(open("/tmp/out.began").read()) * 1000
        heard = next((i + out.start - came for i, tone in enumerate(out.tone) if tone), None)
        say("the device has no output as an application on the host begins to play, and one comes 3 s later: it is heard %s" % ("NOT AT ALL in 4 s" if heard is None else "%d ms after that" % heard))
        return heard is not None

    def ended(self):
        """The host's microphone is taken out of the graph by somebody, as with `pw-cli destroy`."""
        mark = os.path.getsize(self.host.log)
        self.host.tell("pw-cli", "destroy", "spatiand-host.microphone")
        gone = told(self.host.log, "nothing here can be spoken into", mark, 5, 0.001)
        try:
            back = told(self.host.log, "applications here will see one recording device", mark, 10, 0.001)
        except SystemExit:
            back = None
        there = back is not None and "spatiand-host.microphone:" in self.host.tell("pw-link", "-io")
        say("somebody takes the microphone out of the graph: it is %s" % ("back after %d ms" % ((back - gone) * 1000) if there else "NOT back in 10 s"))
        return there

    # --- a host's window put away in the room (`away`) ---

    def room_ask(self, line, device=None):
        """The room's own control socket (crates/spatiand/src/control.rs), as a test drives it."""
        with socket.socket(socket.AF_UNIX) as s:
            s.connect((device or self.device).run + "/spatiand/control")
            s.settimeout(10)
            s.sendall(line.encode() + b"\n")
            said = ""
            while not said.endswith(("end\n", "done\n")) and "failed" not in said:
                data = s.recv(65536)
                if not data:
                    break
                said += data.decode(errors="replace")
            return said

    def window(self, title, device=None, seconds=30):
        """A window of the room's by its title, waited for: its number and its size."""
        until = time.monotonic() + seconds
        while time.monotonic() < until:
            for line in self.room_ask("list", device).splitlines():
                parts = line.split(" ", 5)
                if parts[0] == "window" and len(parts) == 6 and title in parts[5]:
                    return int(parts[1]), parts[3]
            time.sleep(0.2)
        raise SystemExit("no window %r in the room within %d s" % (title, seconds))

    def host_again(self, program):
        """The host, this program of it, started again in its home: its identity and pairings stay."""
        self.hosting.terminate()
        self.hosting.wait()
        after = os.path.getsize(self.host.log)
        self.hosting = self.host.start(program, "--port", str(PORT), log=self.host.log)
        told(self.host.log, "listening for a session", after)

    def measured(self, seconds, pids):
        """What the link carries towards the device, in Mbit/s, and each program's share of a core, in %, for so long."""
        def carried():
            t, down, _ = open("/tmp/carried").read().split()
            return float(t), int(down)
        (t0, d0), c0, began = carried(), {k: cpu(p) for k, p in pids.items()}, time.monotonic()
        time.sleep(seconds + 0.3)
        (t1, d1), c1, span = carried(), {k: cpu(p) for k, p in pids.items()}, time.monotonic() - began
        return (d1 - d0) * 8 / max(0.1, t1 - t0) / 1e6, {k: 100 * (c1[k] - c0[k]) / span for k in pids}

    def told_film(self, title="a film"):
        """What the film's window was told by its host, configure by configure: (when, size, suspended, activated)."""
        out = []
        for line in open("/tmp/%s.told" % title):
            t, size, suspended, activated = line.split()
            out.append((float(t), size, suspended.endswith("1"), activated.endswith("1")))
        return out

    def drew_again(self, mark, title="a film"):
        """How long after it was told it is shown the room had the window's next picture, in ms, as the room said."""
        until = time.monotonic() + 5
        while time.monotonic() < until:
            with open(self.device.log, errors="replace") as f:
                f.seek(mark)
                for line in f:
                    if title in line and " drew again " in line:
                        return int(line.split(" drew again ")[1].split(" ms")[0])
            time.sleep(0.02)
        return None

    def pictures_said(self, begins, ends):
        """What the host said it sent between two places in its log, by its report every two seconds: frames, Mbit/s."""
        with open(self.host.log, errors="replace") as f:
            f.seek(begins)
            text = f.read(max(0, ends - begins))
        frames = [int(l.split(" frames in ")[0].rsplit(" ", 1)[1]) for l in text.splitlines() if " frames in " in l]
        quiet = sum(1 for l in text.splitlines() if "nothing to send" in l)
        return sum(frames), len(frames), quiet

    def away(self, link):
        """Rows: a host's window put away in the room -- what it costs, what is told, and how soon it is back."""
        good = True
        room_says = lambda mark: open(self.device.log, errors="replace").read()[mark:]

        def check(what, ok):
            nonlocal good
            good &= bool(ok)
            if not ok:
                say("%-9s|   NOT SO: %s" % ("", what))

        def round_trip(rows, room, old_host=False):
            """Shown, then away, then back; five times away and back for how soon it is back."""
            self.ask("launch film-sound")
            wid, _ = self.window("a film")
            time.sleep(4)
            pids = {"host": self.hosting.pid, "room": room.pid, "film": pid_of(ME + " --inside-film a film")}
            shown = self.measured(6, pids)
            told_before, mark, host_mark = len(self.told_film()), os.path.getsize(self.device.log), os.path.getsize(self.host.log)
            self.room_ask("hide %d" % wid)
            hidden_at = time.monotonic()
            time.sleep(2.5)
            host_away = os.path.getsize(self.host.log)
            away = self.measured(6, pids)
            host_shown = os.path.getsize(self.host.log)
            out = Heard("/tmp/out")
            heard = gaps(out, round(hidden_at * 1000) + 500, round(hidden_at * 1000) + 8000)
            said_to = self.told_film()[told_before:]
            back = []
            for i in range(5):
                if i:
                    self.room_ask("hide %d" % wid)
                    time.sleep(1.5)
                at = os.path.getsize(self.device.log)
                self.room_ask("show %d" % wid)
                back.append(self.drew_again(at))
                time.sleep(1.5)
            frames, reports, quiet = self.pictures_said(host_away, host_shown)
            last = self.told_film()[told_before:][-1:]
            rows.append((shown, away, heard, said_to, back, (frames, reports, quiet), room_says(mark), open(self.host.log, errors="replace").read()[host_mark:], last))
            return wid

        def row(title, r):
            shown, away, heard, said_to, back, (frames, reports, quiet), _, _, _ = r
            line = lambda m: "%5.1f Mbit/s, the host %4.1f %%, the room %4.1f %%, the film %4.1f %% of a core" % (m[0], m[1]["host"], m[1]["room"], m[1]["film"])
            say("%-9s| %s on show:  %s" % (link, title, line(shown)))
            say("%-9s| %s away:     %s; the host's reports while away: %d frames in %d, %d with nothing to send; "
                "its sound while away: %s; it was told: %s" % ("", title, line(away), frames, reports, quiet, as_said(heard, 7500),
                                                              ", ".join("suspended" if t[2] else "not suspended" for t in said_to) or "nothing"))
            say("%-9s| %s back:     its next picture in the room %s ms after it was shown again" % ("", title, ", ".join(str(b) for b in back)))

        # This build at both ends: f, a and b.
        with self.joined(link, False) as room:
            mine = []
            wid = round_trip(mine, room)
            row("this build:", mine[0])
            shown, away, heard, said_to, back, (frames, reports, quiet), room_said, host_said, last = mine[0]
            check("the room tells the host its window is away", "are away in the room; telling the host" in room_said)
            check("no picture of it leaves the host while it is away (%d frames reported)" % frames, frames == 0 and quiet >= 2)
            check("what the link carries while away is a tenth of what it carried on show", away[0] < shown[0] / 10)
            check("the application is told suspended, and that it is not when it is back", any(t[2] for t in said_to) and last and not last[0][2])
            lost = sum(n for _, n in heard)
            check("its sound goes on while away (%d ms of 7500 missing)" % lost, lost < 150)
            if link == "cable":
                check("back, its picture is new within 0.1 s (%s)" % back, all(b is not None and b <= 100 for b in back))
            else:
                check("back, its picture is new (%s)" % back, all(b is not None for b in back))
            # e: the sizes. The keys to another window and back, and away and back: the film, of a size
            # of its own, is asked for no other; resized by the handles, and away and back before its
            # pictures of that size have come, it ends at the size asked.
            self.ask("launch second")
            other, _ = self.window("second picture")
            told_before = len(self.told_film())
            for _ in range(2):
                self.room_ask("focus %d" % other)
                time.sleep(0.7)
                self.room_ask("focus %d" % wid)
                time.sleep(0.7)
            self.room_ask("hide %d" % wid)
            time.sleep(0.7)
            self.room_ask("show %d" % wid)
            time.sleep(0.7)
            sizes = [t for t in self.told_film()[told_before:]]
            say("%-9s| sizes: as its keys came and went and it was put away and back, it was told %s" % ("", ", ".join("%s%s%s" % (t[1], " suspended" if t[2] else "", " active" if t[3] else "") for t in sizes)))
            check("an application of its own size is asked for no other (%s)" % sorted({t[1] for t in sizes}), sizes and {t[1] for t in sizes} <= {"1280x720", "0x0"})
            check("its keys coming and going tell it so (a configure each)", any(t[3] for t in sizes) and any(not t[3] for t in sizes))
            told_before = len(self.told_film())
            self.room_ask("size %d 1024 576" % wid)
            time.sleep(1.5)
            _, size_now = self.window("a film")
            self.room_ask("size %d 1152 640" % wid)
            self.room_ask("hide %d" % wid)
            self.room_ask("show %d" % wid)
            time.sleep(2.5)
            _, size_last = self.window("a film")
            resized = [t[1] for t in self.told_film()[told_before:]]
            say("%-9s| sizes: resized by the handles to 1024x576 it is %s; to 1152x640 and away and back at once, %s; it was told %s" % ("", size_now, size_last, ", ".join(resized)))
            check("resized, it is the size asked (%s)" % size_now, size_now == "1024x576")
            check("resized, put away and back before its pictures came, it ends at the size asked (%s)" % size_last, size_last == "1152x640" and resized and resized[-1] == "1152x640")
            # c: away as the session leaves.
            self.room_ask("hide %d" % wid)
            time.sleep(1)
            told_before = len(self.told_film())
        time.sleep(1.5)
        left = self.told_film()[told_before:]
        check("the session gone, the window is told it is not away (%s)" % left, left and not left[-1][2])
        with self.joined(link, False) as room:
            wid, _ = self.window("a film")
            pids = {"host": self.hosting.pid, "room": room.pid, "film": pid_of(ME + " --inside-film a film")}
            again = self.measured(3, pids)
            told_before = len(self.told_film())
            check("a session attached again begins with none away: its pictures come (%.1f Mbit/s)" % again[0], again[0] > 2)
            self.room_ask("hide %d" % wid)
            time.sleep(1)
            check("and is told its own (suspended again)", any(t[2] for t in self.told_film()[told_before:]))
            # Another device takes the host over while this one has the window away.
            told_before = len(self.told_film())
            other = Computer("device-%s" % link)
            for name in ("identity.cert", "identity.key"):
                os.makedirs(other.home + "/.config/spatiand", exist_ok=True)
                shutil.copy(self.second + "/" + name, other.home + "/.config/spatiand/")
            shutil.copy(self.device.home + "/.config/spatiand/prefs.toml", other.home + "/.config/spatiand/")
            after = os.path.getsize(self.host.log)
            second = other.start(self.room, log=other.log, SPATIAND_BACKEND="headless", SPATIAND_HMD="null", SPATIAND_INPUT="off", XDG_CONFIG_HOME=other.home + "/.config")
            try:
                told(self.host.log, "session", after)
                self.window("a film", other)
                time.sleep(2)
                took = self.told_film()[told_before:]
                check("another device attaching begins with none away: the window is told so (%s)" % took, took and not took[-1][2])
                theirs = self.measured(3, {"host": self.hosting.pid, "room": second.pid, "film": pid_of(ME + " --inside-film a film")})
                check("and its pictures go to that device (%.1f Mbit/s)" % theirs[0], theirs[0] > 2)
                say("%-9s| sessions: the one that had it away gone, it was told %s; attached again, %.1f Mbit/s of it; put away there, told so; "
                    "another device taking over then, it was told %s and %.1f Mbit/s of it went there" % (
                        "", "not suspended" if left and not left[-1][2] else "NOTHING", again[0], "not suspended" if took and not took[-1][2] else "NOTHING", theirs[0]))
            finally:
                second.terminate()
                second.wait()
        # d: either end built before it. A host of before, with this room: the before of the measurement.
        if self.old:
            self.end(ME + " --inside-film", "node.name = the-film")
            self.host_again(self.old + "/spatiand-host")
            with self.joined(link, False) as room:
                theirs = []
                round_trip(theirs, room, old_host=True)
                row("old host:", theirs[0])
                shown, away, heard, said_to, back, _, room_said, host_said, _ = theirs[0]
                check("to a host before it nothing is said", "are away in the room; telling the host" not in room_said)
                check("and its window goes on as before: never told it is away, its pictures sent (%.1f Mbit/s away; told %s)" % (away[0], [t[1] for t in said_to]),
                      not any(t[2] for t in said_to) and away[0] > shown[0] / 2)
            self.end(ME + " --inside-film", "node.name = the-film")
            self.host_again(self.server)
            mark = os.path.getsize(self.host.log)
            with self.joined(link, False, room=self.old + "/spatiand") as room:
                self.ask("launch film-sound")
                self.window("a film")
                time.sleep(3)
                pids = {"host": self.hosting.pid, "room": room.pid, "film": pid_of(ME + " --inside-film a film")}
                oldroom = self.measured(4, pids)
                said = open(self.host.log, errors="replace").read()[mark:]
                say("%-9s| old room: on show %5.1f Mbit/s; the host said %s" % (link, oldroom[0], "nothing of windows away" if " is away in the room" not in said else "WINDOWS AWAY"))
                check("a room before it says nothing of it, and its windows are sent as before", oldroom[0] > 2 and " is away in the room" not in said)
            self.end(ME + " --inside-film", "node.name = the-film")
        self.end(ME + " --inside-film", "node.name = the-film")
        return good

    def sizes(self, link):
        """Rows: windows of sizes that a codec pads -- the size each is in the room, and what its application is asked."""
        good = True

        def check(what, ok):
            nonlocal good
            good &= bool(ok)
            if not ok:
                say("%-9s|   NOT SO: %s" % ("", what))

        def settled(title, want, seconds=8):
            """The size of that window in the room, waited for: the last it had if it is never the one wanted."""
            until = time.monotonic() + seconds
            while time.monotonic() < until:
                _, size = self.window(title)
                if size == want:
                    break
                time.sleep(0.2)
            time.sleep(0.5)
            return self.window(title)[1]

        with self.joined(link, False):
            self.ask("launch second")
            other, _ = self.window("second picture")

            def restated(title, wid, want):
                """The keys to the other window and back, and away and back: what its application was told of its size."""
                before = len(self.told_film(title))
                for line in ("focus %d" % other, "focus %d" % wid, "hide %d" % wid, "show %d" % wid):
                    self.room_ask(line)
                    time.sleep(0.7)
                told = sorted({t[1] for t in self.told_film(title)[before:]} - {"0x0"})
                check("told its size again, it is told %s and no other (%s)" % (want, ", ".join(told)), set(told) <= {want})
                return ", ".join(told) or "none"

            self.ask("launch odd")
            odd, _ = self.window("an odd one")
            is_ = settled("an odd one", "1001x601")
            check("a window of its own size of 1001x601 is that in the room (%s)" % is_, is_ == "1001x601")
            say("%-9s| of its own size, 1001x601: %s in the room; told again: %s" % (link, is_, restated("an odd one", odd, "1001x601")))
            self.ask("launch film")
            wid, _ = self.window("a film")
            settled("a film", "1280x720")
            for asked_, want in (("1000 600", "1000x600"), ("1001 601", "1000x600"), ("1200 700", "1200x700"), ("1366 768", "1366x768")):
                self.room_ask("size %d %s" % (wid, asked_))
                is_ = settled("a film", want)
                check("asked to be %s, it is %s in the room (%s)" % (asked_.replace(" ", "x"), want, is_), is_ == want)
                say("%-9s| asked to be %s: %s in the room; told again: %s" % ("", asked_.replace(" ", "x"), is_, restated("a film", wid, want)))
        self.end("--inside-film")
        return good

    def display(self):
        """The host's X server: what of it is there while the host runs and after, and another's beside it."""
        good, sockets = True, "/tmp/.X11-unix"

        def files():
            """What there is of displays: the locks and the sockets, each with its number as a file."""
            return {f: os.lstat(f).st_ino for f in sorted(glob.glob("/tmp/.X*-lock") + glob.glob(sockets + "/X*"))}

        def row(what, there, ok):
            nonlocal good
            good &= bool(ok)
            say("%-34s| %s%s" % (what, " ".join(there) or "nothing", "" if ok else "   NOT SO"))

        def host_ends():
            self.hosting.terminate()
            self.hosting.wait()
            return files()

        def host_begins():
            after = os.path.getsize(self.host.log)
            self.hosting = self.host.start(self.server, "--port", str(PORT), log=self.host.log)
            told(self.host.log, "X server ready on :", after)
            return files()

        there = files()
        row("a host runs", there, len(there) == 2)
        there = host_ends()
        row("it has ended", there, not there)
        for one in there:
            os.unlink(one)
        # Somebody's who has the first number and no lock: two sockets, as an X server has them.
        with socket.socket(socket.AF_UNIX) as at, socket.socket(socket.AF_UNIX) as nameless:
            until = time.monotonic() + 10
            while True:
                try:
                    # (The Xwayland of the host that has ended has it for a moment more.)
                    nameless.bind("\0" + sockets + "/X0")
                    break
                except OSError:
                    if time.monotonic() > until:
                        raise
                    time.sleep(0.02)
            at.bind(sockets + "/X0")
            at.listen(8)
            nameless.listen(8)
            its = files()
            there = host_begins()
            row("a host beside a server of no lock", there, len(there) == 3 and its.items() <= there.items() and "/tmp/.X0-lock" not in there)
            there = host_ends()
            row("that host has ended", there, there == its)
        # And one that has gone and left its file is no reason to keep off.
        there = host_begins()
        row("a host after that server is gone", there, sorted(there) == ["/tmp/.X0-lock", sockets + "/X0"])
        return good

    def lent(self):
        """A host that starts without the GPU, which its account is lent then."""
        good = True

        def row(what, is_, ok):
            nonlocal good
            good &= bool(ok)
            say("%-34s| %s%s" % (what, is_, "" if ok else "   NOT SO"))

        def says():
            check = self.host.tell(self.server, "--check")
            return self.ask("pictures"), next((line.strip() for line in check.splitlines() if "applications shown" in line), check)

        self.hosting.terminate()
        self.hosting.wait()
        os.makedirs("/tmp/lent/dri")
        node = "/tmp/lent/dri/renderD128"
        os.close(os.open(node, os.O_CREAT, 0))
        after = os.path.getsize(self.host.log)
        self.hosting = self.host.start(self.server, "--port", str(PORT), log=self.host.log, SPATIAND_RENDER_NODE=node)
        told(self.host.log, "cannot show applications", after)
        time.sleep(2)
        shows, check = says()
        row("a host starts, the GPU not lent", shows, shows.startswith("pictures no") and "may not use its GPU" in shows)
        row("--check where that is lent now", check, "not by the host that is running here" in check)
        after = os.path.getsize(self.host.log)
        os.symlink("/dev/dri/renderD128", node + "-")
        lent = time.monotonic()
        os.rename(node + "-", node)
        try:
            shown = told(self.host.log, "X server ready on :", after, 10) - lent
            time.sleep(1)
        except SystemExit:
            shown = None
        shows, check = says()
        row("it is lent", "%s%s" % (shows, "" if shown is None else ", %.1f s after" % shown), shown is not None and shows.startswith("pictures yes"))
        row("--check", check, ": yes" in check.replace("  ", " "))
        name = open("/proc/%d/comm" % self.hosting.pid).read().strip()
        row("which host that is", "%s, %s" % ("the same process" if self.hosting.poll() is None else "another", name), self.hosting.poll() is None and name == "spatiand-host")
        started = self.ask("launch plays")
        row("an application is started there", started, started.startswith("launched"))
        return good

    def graph(self):
        """What the two do with their PipeWire's graph. After the first of it no device is joined to the host."""
        good = self.none_yet()
        good &= self.ended()
        draw = random.Random(5)
        if not self.ask("launch plays").startswith("launched"):
            raise SystemExit("the host did not start the application")
        time.sleep(3)
        times = []
        for _ in range(20):
            time.sleep(draw.random())
            times.append(self.asked())
        times.sort()
        say("an application begins to record: the session is asked after %d ms at the least, %d in the middle, %d at the most (%d times)" % (times[0], times[len(times) // 2], times[-1], len(times)))
        self.end("node.name = the-app")
        time.sleep(3)
        self.idle("nothing changes, with a sink and the microphone there")
        good &= self.back("PipeWire is stopped and started", False)
        good &= self.back("the same, its socket held", True)
        self.host.silence()
        time.sleep(5)
        self.idle("nothing changes, with no PipeWire there")
        return good

    def when(self, plan, heard, begins, ends, least=None, most=None):
        """When the plan began, by what was recorded beside it."""
        least, most = begins if least is None else least, ends if most is None else most
        for at in range(max(begins, heard.start), min(ends, heard.start + len(heard.loud)) - 1500, 100):
            by = behind(heard.bits, plan, at - heard.start, 1500, least - heard.start, most - heard.start)
            if by is not None:
                plan.began = heard.start + by
                return
        raise SystemExit("what was played cannot be made out")

    def later(self, late):
        """How late, in words: the least and the most of it."""
        if not late:
            return "?"
        low, high = min(l for _, l in late), max(l for _, l in late)
        return "%d ms" % high if high - low < 4 else "%d to %d ms" % (low, high)

    def stands(self):
        """When the link stood still: [(from, until)]."""
        return [tuple(float(x) * 1000 for x in line.split()) for line in open("/tmp/stalls")]

    def clear(self, late, window=1000):
        """Those of them that no stall lies in, nor what was held back by one: there the sound is late by two amounts."""
        stands = self.stands()
        return [(t, l) for t, l in late if not any(a < t + window and t < b + 300 for a, b in stands)]

    def stalled(self, late, part):
        """How late it is after each of the link's stalls."""
        after = [next((l for t, l in late if b < t < b + 1500), None) for _, b in self.stands() if part[0] < b < part[1]]
        if any(after):
            say("%-9s|   once a stall is over: %s ms" % ("", " ".join(str(l) for l in after if l is not None)))

    def held(self, which, found, part, late):
        """Whether a row is as it should be."""
        share, latest = LIMITS[which]
        long = part[1] - part[0]
        stalls = LINKS[which[1]][3] * (long / 1000 / LINKS[which[1]][2] + 1) if LINKS[which[1]][2] else 0
        lost = sum(n for _, n in found)
        wrong = []
        if lost - stalls > long * share / 100:
            wrong.append("%d ms of it missing, where at most %d may be" % (lost, stalls + long * share / 100))
        if not late or max(l for _, l in late) > latest:
            wrong.append("later than %d ms" % latest)
        if wrong:
            say("%-9s|   NOT as it should be: %s" % ("", ", ".join(wrong)))
        return not wrong

    def seen(self, late):
        if self.show:
            say("%-9s|   %s" % ("", " ".join("%.2f:%d" % ((t - late[0][0]) / 1000, l) for t, l in late)))


def inside(work, a):
    if os.getppid() != 1:  # what ends programs by their names is for the sandbox alone
        return "this part is for the sandbox"
    os.makedirs("/tmp/.X11-unix", mode=0o1777)
    rig, good = None, True
    try:
        rig = Rig(a["programs"], a["seconds"], a["late"], a["film"], a["show"], a.get("old", ""))
        for what, title in (("sound", "An application's sound on the device"), ("voice", "The device's microphone in applications on the host"),
                            ("away", "A host's window put away in the room, and back"), ("sizes", "The size of a host's window in the room")):
            if what in a["what"]:
                say(title)
                for link in a["links"]:
                    good &= getattr(rig, what)(link)
        if "display" in a["what"]:
            say("The host's own X server")
            good &= rig.display()
        if "lent" in a["what"]:
            say("A host that the GPU is lent to after it has started")
            good &= rig.lent()
        if "graph" in a["what"]:
            say("The two and their PipeWire's graph")
            good &= rig.graph()
        for log in ("host", "device"):
            for line in open("/tmp/%s.log" % log, errors="replace"):
                good &= "panicked" not in line
                if "panicked" in line or (a["show"] and ("sound" in line or "microphone" in line)):
                    say("   %s: %s" % (log, line.strip()[:220]))
    except SystemExit as e:
        say(e)
        return 2
    finally:
        for name in os.listdir("/tmp"):
            if os.path.isfile("/tmp/" + name) and not name.startswith("."):
                shutil.copy("/tmp/" + name, work)
    say("all as it should be" if good else "NOT all as it should be")
    return 0 if good else 1


if __name__ == "__main__":
    role, args = sys.argv[1] if len(sys.argv) > 1 else "", sys.argv[2:]
    if role == "--inside":
        sys.exit(inside(args[0], json.loads(args[1])))
    elif role == "--inside-play":
        play(int(args[0]), bool(args[1]), args[2])
    elif role == "--inside-record":
        record(args[0], args[1:])
    elif role == "--inside-film":
        film(*args[:3])
    elif role == "--inside-relay":
        relay(args[0], float(args[1]) / 1000, float(args[2]) / 1000, float(args[3]), float(args[4]) / 1000)
    else:
        sys.exit(sealed(asked(sys.argv[1:])))
