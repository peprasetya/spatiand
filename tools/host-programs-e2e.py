#!/usr/bin/env python3
"""Real programs on a host (spatiand-host), used as a person in the room uses them: their menus, dialogs and lists, typing
and copying, the wheel, dragging, full screen.

    tools/host-programs-e2e.py [target/debug] [--only menus typing:gtk3,qt6x] [--host <another build's spatiand-host>]
                               [--out <folder>] [--list]

The programs are small ones of the rig's own (tools/host-programs: GTK 3, Qt 6, Tk, SDL 2) and a page in Chrome, each of
the toolkits by Wayland and -- the name with an x at its end -- by X11. Each writes down what it is told and where its
parts are, and that is what is checked: a row is chosen when the program says that it was, never by how it looks. What a
window looks like is kept beside it, a picture for each step (`--out`), to be looked at. **A toolkit that is not installed
is passed over, and said so.** A case takes ten seconds or so for each program: name a few with `--only`, a run of all of
them is ten minutes.

The session is `driven-session` (cargo build -p spatiand-stream --example driven-session), which says to the host what it is
told to: the pointer goes where a hand would take it, in steps, and a key is down for 8 ms. `--host` is another build of
the host with the same session: how a thing was before it was cured.

All of it runs in a sandbox of its own (bubblewrap): no network, no sound, a session bus, a home, a clipboard and a runtime
folder of its own in memory; under a memory limit where the user's manager is reached (from a runtime folder of the rig's
own it is not: give the limit around it). Nothing of anyone's desktop is seen or touched.
"""
import argparse
import glob
import json
import os
import shutil
import signal
import socket
import struct
import subprocess
import sys
import threading
import time
import zlib

sys.dont_write_bytecode = True
ME = os.path.realpath(__file__)
PROGRAMS = os.path.join(os.path.dirname(ME), "host-programs")
PORT = 47000
LIBRARIES = os.environ.get("LD_LIBRARY_PATH", "")
HOME, RUN = "/tmp/home", "/run/user/%d" % os.getuid()
LEFT, RIGHT = 0x110, 0x111

# The evdev code of each key by what it types or is called.
KEYS = dict(zip("1234567890-=", range(2, 14)))
KEYS.update(zip("qwertyuiop[]", range(16, 28)))
KEYS.update(zip("asdfghjkl;'`", range(30, 42)))
KEYS.update(zip("\\zxcvbnm,./", range(43, 54)))
KEYS.update({"esc": 1, "backspace": 14, "tab": 15, "enter": 28, "ctrl": 29, "shift": 42, "alt": 56, " ": 57, "f11": 87, "f12": 88})
KEYS.update({"f%d" % n: 58 + n for n in range(1, 11)})
KEYS.update({"home": 102, "up": 103, "left": 105, "right": 106, "end": 107, "down": 108, "delete": 111})
SHIFTED = dict(zip('~!@#$%^&*()_+{}|:"<>?', "`1234567890-=[]\\;',./"))


# --- the host, and the session that is attached to it ---

class Host:
    """A host in a place of its own with these applications, and a session at it that does what it is told."""

    def __init__(self, a, applications):
        self.out, self.failed, self.began = a["out"], 0, time.time()
        os.makedirs(HOME + "/.config/spatiand-host", mode=0o700, exist_ok=True)
        os.makedirs(RUN, mode=0o700, exist_ok=True)
        os.makedirs("/tmp/.X11-unix", exist_ok=True)
        os.chmod("/tmp/.X11-unix", 0o1777)
        bus = "unix:path=%s/bus" % RUN
        self.env = dict(os.environ, HOME=HOME, XDG_RUNTIME_DIR=RUN, RUST_LOG="info,spatiand_host=debug", DBUS_SESSION_BUS_ADDRESS=bus)
        open(RUN + "/bus.conf", "w").write(
            '<busconfig><type>session</type><listen>%s</listen><standard_session_servicedirs/><apparmor mode="disabled"/><policy context="default">'
            '<allow send_destination="*" eavesdrop="true"/><allow eavesdrop="true"/><allow own="*"/></policy></busconfig>' % bus)
        self.bus = subprocess.Popen(["dbus-daemon", "--nofork", "--nopidfile", "--config-file=" + RUN + "/bus.conf"], env=self.env,
                                    stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        entry = "[[app]]\nid = %s\nname = %s\nexec = %s\nargs = %s\n\n"
        with open(HOME + "/.config/spatiand-host/apps.toml", "w") as file:
            for name, command in applications.items():
                file.write(entry % tuple(map(json.dumps, (name, name, command[0], command[1:]))))
        probe = os.path.join(a["programs"], "examples/driven-session")
        tell = lambda *argv: subprocess.run(argv, env=self.env, stdin=subprocess.DEVNULL, capture_output=True, text=True).stdout
        host_is = tell(a["host"], "--fingerprint").split()[-1]
        probe_is = next(line for line in tell(probe).splitlines() if line.startswith("this probe is")).split()[-1]
        tell(a["host"], "--trust", probe_is)
        self.log_path = os.path.join(self.out, "host.log")
        log = open(self.log_path, "w")
        self.host = subprocess.Popen([a["host"], "--port", str(PORT)], env=self.env, stdin=subprocess.DEVNULL, stdout=log, stderr=log)
        until = time.time() + 60
        while "X server ready" not in open(self.log_path).read():
            if time.time() > until or self.host.poll() is not None:
                self.host.kill()
                sys.exit("the host is not there:\n" + open(self.log_path).read()[-3000:])
            time.sleep(0.1)
        self.windows, self.heard, self.drawn, self.shots, self.used = {}, [], {}, {}, []
        self.holds, self.rate, self.given = {}, 0, 0
        self.changed = threading.Condition()
        self.at = None
        self.session = subprocess.Popen([probe, "127.0.0.1:%d" % PORT, host_is], env=self.env, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                        stderr=open(os.path.join(self.out, "session.log"), "w"), text=True, bufsize=1)
        threading.Thread(target=self.listen, daemon=True).start()
        if not self.until(lambda: any("Welcome" in m for m in self.heard), 15):
            sys.exit("the session is not let in")
        self.say({"Reads": {"beside": True, "shapes": True}})

    def listen(self):
        for line in self.session.stdout:
            with self.changed:
                if line.startswith("picture "):
                    self.drawn[int(line.split()[1])] = time.time()
                elif line.startswith("shot "):
                    self.shots[int(line.split()[1])] = int(line.split()[2])
                elif line.startswith(("{", '"')):
                    message = json.loads(line)
                    message = message if isinstance(message, dict) else {message: None}
                    self.heard.append(message)
                    self.hears(*next(iter(message.items())))
                self.changed.notify_all()

    def hears(self, what, body):
        """What a room does at once: a new window has the keyboard, as has the one used last when that closes, and a paste is given what it holds."""
        if what == "Opened":
            self.windows[body["window"]] = dict(body, open=True)
            self.focus(body["window"])
        elif what == "Closed" and body["window"] in self.windows:
            self.windows[body["window"]]["open"] = False
            self.used.remove(body["window"])
            if self.used:
                self.say({"Focus": {"window": self.used[-1]}})
        elif what in ("Retitled", "Stream") and body["window"] in self.windows:
            self.windows[body["window"]].update(body)
        elif what == "Part" and body["window"] in self.windows:
            self.windows[body["window"]]["part"] = body
        elif what == "Clipboard" and "Want" in body:
            kind, pieces = body["Want"]["mime_type"], body["Want"].get("pieces")
            self.given += 1
            file = "/tmp/given-%d" % self.given
            open(file, "wb").write(self.holds.get(kind, b""))
            self.tell("give %s %s %s %d" % (file, kind, "-" if pieces is None else pieces, self.rate))

    def tell(self, line):
        try:
            self.session.stdin.write(line + "\n")
            self.session.stdin.flush()
        except (BrokenPipeError, ValueError):
            pass

    def say(self, message):
        self.tell(json.dumps(message))

    def until(self, so, seconds=10):
        """Whether it comes to be `so` in that time."""
        until = time.time() + seconds
        with self.changed:
            while not so():
                if time.time() > until:
                    return False
                self.changed.wait(0.1)
        return True

    def note(self, *words):
        print("%6.1f " % (time.time() - self.began), *words, flush=True)

    def check(self, so, what, detail=""):
        self.failed += not so
        self.note("  ok  " if so else " FAIL ", what, "" if so else "-- %s" % (detail,))
        return so

    # --- windows ---

    def open_ones(self, name):
        return [w for w, is_ in sorted(self.windows.items()) if is_["open"] and is_["app"] == name]

    def size(self, window):
        """Of the window in its picture, which is larger while something hangs past its edge."""
        is_ = self.windows[window]
        return tuple(is_["part"]["inside"][2:]) if "part" in is_ else (is_["width"], is_["height"])

    def shown(self, window, x, y):
        """Whether the room shows this place of its picture: in the window, or in what hangs beside it."""
        is_ = self.windows[window]
        boxes = [(0, 0) + self.size(window)] + is_.get("part", {}).get("beside", [])
        return x < is_["width"] and y < is_["height"] and any(left <= x < left + w and top <= y < top + h for left, top, w, h in boxes)

    def still(self, window, for_=0.4, most=2):
        """Waits until no picture of it has come for a while."""
        until = time.time() + most
        time.sleep(0.15)
        while time.time() < until and time.time() - self.drawn.get(window, time.time()) < for_:
            time.sleep(0.05)

    def another(self, than, seconds=8):
        """A window that is not one of `than`, drawn; or None."""
        new = lambda: [w for w, is_ in self.windows.items() if w not in than and is_["open"]]
        if not self.until(new, seconds):
            return None
        window = max(new())
        self.still(window)
        return window

    def picture(self, window, name):
        """What the session has of it, as a picture in the folder: its path, or None."""
        self.still(window)
        raw, png, kept = "/tmp/shot.hevc", "/tmp/shot.png", os.path.join(self.out, name + ".png")
        self.shots.pop(window, None)
        self.tell("shot %d %s" % (window, raw))
        if not self.until(lambda: window in self.shots, 5) or not shutil.which("ffmpeg"):
            return None
        # A codec's picture is in whole blocks: what is more of it than the stream is said to be is no picture.
        crop = "crop=min(iw\\,%(width)d):min(ih\\,%(height)d):0:0" % self.windows[window]
        # (Each picture of the stream is written over the one before: not to the folder, which may be on another machine.)
        if subprocess.run(["ffmpeg", "-loglevel", "error", "-y", "-i", raw, "-vf", crop, "-update", "1", "-pix_fmt", "rgb24", png],
                          env=dict(self.env, LD_LIBRARY_PATH=""), stdin=subprocess.DEVNULL, stderr=subprocess.DEVNULL).returncode:
            return None
        return shutil.copyfile(png, kept)

    def resize(self, window, width, height):
        self.say({"Configure": {"window": window, "width": width, "height": height}})
        return self.until(lambda: self.size(window) == (width, height), 5)

    def kill(self, name):
        with socket.socket(socket.AF_UNIX) as s:
            s.connect(RUN + "/spatiand-host/control")
            s.settimeout(5)
            s.sendall(b"kill %s\n" % name.encode())
            s.recv(4096)
        self.until(lambda: not self.open_ones(name), 5)

    # --- hands ---

    def input(self, window, what, after=0.008):
        self.say({"InputAt": {"window": window, "input": what, "time_ms": int(time.time() * 1000) & 0xffffffff}})
        time.sleep(after)

    def move(self, window, x, y, steps=4):
        """The pointer to there, from where it was in that window, or from a little before there."""
        was = self.at[1:] if self.at and self.at[0] == window else (x - 20, y - 20)
        for n in range(1, steps + 1):
            self.input(window, {"Motion": {"x": was[0] + (x - was[0]) * n / steps, "y": was[1] + (y - was[1]) * n / steps}})
        self.at = window, x, y

    def focus(self, window):
        """The keyboard, as the room gives it to a window that is pressed in."""
        if self.used[-1:] != [window]:
            self.used = [w for w in self.used if w != window] + [window]
            self.say({"Focus": {"window": window}})

    def button(self, window, pressed, button=LEFT):
        if pressed:
            self.focus(window)
        # (Of a window that closed at the press no session says that the button came up.)
        if pressed or self.windows[window]["open"]:
            self.input(window, {"Button": {"button": button, "pressed": pressed}}, 0.04)

    def press(self, window, x, y, button=LEFT, times=1, after=0.3):
        self.move(window, x, y)
        time.sleep(0.05)
        for _ in range(times):
            self.button(window, True, button)
            self.button(window, False, button)
        time.sleep(after)

    def drag(self, window, start, end, held=lambda: None):
        """From a place in a window to another in it, as the room does: what goes down in a window is moved and let go of there. `held` is done before that."""
        self.move(window, *start)
        self.button(window, True)
        time.sleep(0.1)
        self.move(window, *end, steps=12)
        time.sleep(0.2)
        held()
        self.button(window, False)
        time.sleep(0.3)

    def scroll(self, window, notches):
        for _ in range(abs(notches)):
            self.input(window, {"Scroll": {"horizontal": 0.0, "vertical": 15.0 if notches > 0 else -15.0}}, 0.03)

    def key(self, window, *keys, after=0.05):
        """Each of them, one after another: `ctrl+c` is held together."""
        for one in keys:
            codes = [KEYS[name] for name in (one.split("+") if len(one) > 1 else [one])]
            for pressed, order in ((True, codes), (False, codes[::-1])):
                for code in order:
                    self.input(window, {"Key": {"code": code, "pressed": pressed}})
            time.sleep(after)

    def type(self, window, text):
        """A character with a key as that key, any other as the character, as the room does."""
        for c in text:
            low = SHIFTED.get(c, c.lower())
            if low in KEYS:
                self.key(window, low if low == c else "shift+" + low, after=0)
            else:
                self.input(window, {"Text": {"character": c}}, 0.03)
        time.sleep(0.2)

    # --- what the pointer looks like ---

    def shape(self, *names, seconds=1):
        """What the host last said the pointer looks like, once that is one of these: what the themes here call it, or `own`, the session's."""
        def looks():
            said = next((m["Cursor"] for m in reversed(self.heard) if "Cursor" in m), None)
            if not said or not said["width"]:
                return {"own"} if said else {"nothing was ever said"}
            return cursors().get((said["width"], said["height"], bytes(said["pixels"])), {"a picture of %dx%d" % (said["width"], said["height"])})
        self.until(lambda: looks() & set(names), seconds)
        return looks()

    def pointer(self, name):
        """A picture of it in the folder: its path, or None where it is the session's own, or cannot be made here."""
        said = next((m["Cursor"] for m in reversed(self.heard) if "Cursor" in m), {"width": 0})
        if not said["width"] or not shutil.which("ffmpeg"):
            return None
        kept = os.path.join(self.out, name + ".png")
        subprocess.run(["ffmpeg", "-loglevel", "error", "-y", "-f", "rawvideo", "-pix_fmt", "bgra", "-s", "%dx%d" % (said["width"], said["height"]), "-i", "-",
                        "-update", "1", kept], env=dict(self.env, LD_LIBRARY_PATH=""), input=bytes(said["pixels"]), stderr=subprocess.DEVNULL)
        return kept

    # --- the clipboard ---

    def copy(self, rate=0, **forms):
        """The session has copied this: `text`, or a `png`. It is given to who pastes it at `rate` megabytes a second, as a link would: 0 is at once."""
        self.holds = {{"text": "text/plain;charset=utf-8", "png": "image/png"}[kind]: data for kind, data in forms.items()}
        self.rate = rate * 1000000
        text = forms.get("text")
        self.say({"Clipboard": {"Offer": {"mime_types": list(self.holds), "text": text and text.decode(), "bytes": max(map(len, forms.values()))}}})
        time.sleep(0.3)

    def copied(self):
        """What the host last said was copied there."""
        said = [m["Clipboard"]["Offer"] for m in self.heard if "Clipboard" in m and "Offer" in m["Clipboard"]]
        return said[-1] if said else {}

    def taken(self, kind="text/plain;charset=utf-8"):
        """What the session gets where it pastes what was copied there."""
        before = len(self.heard)
        self.say({"Clipboard": {"Want": {"mime_type": kind, "pieces": 1}}})
        # Whole from a host that knows no pieces.
        given = lambda: [next(iter(m["Clipboard"].values())) for m in self.heard[before:] if {"Data", "Piece"} & set(m.get("Clipboard") or {})]
        whole = self.until(lambda: any(not one.get("more") for one in given()), 6)
        return b"".join(bytes(one["bytes"]) for one in given()) if whole else None

    def end(self):
        self.session.stdin.close()
        self.session.wait(10)
        self.host.terminate()
        try:
            self.check(self.host.wait(20) == 0, "the host ends", self.host.returncode)
        except subprocess.TimeoutExpired:
            self.check(False, "the host ends", "not in 20 s")
            self.host.kill()
        self.bus.kill()
        ends = False
        for line in open(self.log_path):
            ends |= "asked to stop" in line
            # (What was still connected to it then says that it is gone.)
            if " ERROR " in line and not ends or "panicked" in line:
                self.check(False, "the host's log", line.strip()[:200])


def cursors():
    """The pictures of the cursor themes that are installed, by size and pixels: what each is called."""
    if not cursors.known:
        for theme in glob.glob("/usr/share/icons/*/cursors"):
            for name in os.listdir(theme):
                file = open(os.path.join(theme, name), "rb").read()
                count = struct.unpack_from("<I", file, 12)[0] if file.startswith(b"Xcur") else 0
                for kind, _, at in struct.iter_unpack("<III", file[16:16 + 12 * count]):
                    if kind == 0xfffd0002:
                        width, height = struct.unpack_from("<II", file, at + 16)
                        cursors.known.setdefault((width, height, file[at + 36:at + 36 + width * height * 4]), set()).add(name)
    return cursors.known


cursors.known = {}


class Program:
    """One of the rig's own programs: its window, what it says and where its parts are."""

    def __init__(self, host, name):
        self.host, self.name, self.log = host, name, "%s/%s.log" % (HOME, name)
        # (Each writes on behind what the one before it did.)
        self.read = os.path.getsize(self.log) if os.path.exists(self.log) else 0
        before = set(host.windows)
        host.say({"Launch": {"app": name}})
        self.window = host.another(before, 25)
        if self.window is not None:
            self.heard("up", 10)
            # (SDL makes its window anew as it first draws in it.)
            host.still(self.window)
            self.window = host.open_ones(name)[-1]
            host.note("%s: window %d, %dx%d" % ((name, self.window) + host.size(self.window)))

    def lines(self):
        """What it has said and nothing has been made of yet."""
        text = open(self.log, "rb").read()[self.read:] if os.path.exists(self.log) else b""
        return text[:text.rfind(b"\n") + 1].decode().splitlines()

    def done(self):
        """Lets go of what it has said so far."""
        self.read = open(self.log, "rb").read().rfind(b"\n") + 1

    def heard(self, start, seconds=3):
        """The rest of the first line said since the last `done` that starts with this; None if none comes."""
        found = lambda: [line[len(start):].strip() for line in self.lines() if line.startswith(start)]
        return found()[0] if self.host.until(found, seconds) else None

    def last(self, start, settles=0.4):
        """The rest of the last such line, once it has said nothing for a moment."""
        count = -1
        while count != len(self.lines()):
            count = len(self.lines())
            time.sleep(settles)
        found = [line[len(start):].strip() for line in self.lines() if line.startswith(start)]
        return found[-1] if found else None

    def content(self):
        """How large it says that its content is, as it last was."""
        return [(int(words[1]), int(words[2])) for words in map(str.split, open(self.log).read().splitlines()) if words[0] == "content"][-1]

    def box(self, part):
        """A part of it, in its window's picture: x, y, width, height."""
        lines = [line.split() for line in open(self.log).read().splitlines()]
        width, height = self.content()
        x, y, *size = [list(map(int, line[2:])) for line in lines if line[:2] == ["at", part]][-1]
        full = self.host.size(self.window)
        # The content is at the bottom of the window, with the toolkit's own bar above.
        return (x + (full[0] - width) // 2, y + full[1] - height, *size)

    def middle(self, part, x=0.5, y=0.5):
        box = self.box(part)
        return box[0] + box[2] * x, box[1] + box[3] * y

    def press(self, part, x=0.5, y=0.5, **how):
        self.host.press(self.window, *self.middle(part, x, y), **how)

    def picture(self, name):
        return self.host.picture(self.window, "%s-%s" % (self.name, name))

    def file(self, row):
        """Its first menu opened by the pointer, and this row of it reached by the keys. (Tk begins on the first, the others above it.)"""
        self.press("file")
        self.host.key(self.window, *["down"] * (row - (self.name == "tk")), after=0.15)

    def end(self):
        self.host.kill(self.name)


# --- the cases: a host and the program's name, each a program of its own from its start ---

def menus(h, name):
    """A menu three deep by the keys, one opened by the other button by the pointer, and one that is longer than its window."""
    p = Program(h, name)
    p.file(4)
    h.key(p.window, "right", "down", "right", after=0.15)
    p.picture("menu-3")
    p.done()
    h.key(p.window, "enter")
    h.check(p.heard("chose") == "Deep", name + ": the row three menus deep is chosen by the keys", p.lines())
    part = "text" if name == "tk" else "drop"
    p.press(part, button=RIGHT)
    p.picture("context")
    p.done()
    x, y = p.middle(part)
    # Somewhere by where it was pressed: a row of it is under the pointer a little to the right, up or down.
    for dy in (12, 30, -12, -30):
        h.move(p.window, x + 12, y + dy)
        time.sleep(0.15)
        if p.last("over", 0.1):
            break
    lit = p.last("over", 0.2)
    h.press(p.window, x + 12, y + dy)
    h.check(lit and p.heard("chose") == lit, name + ": the row under the pointer is chosen of a menu of the other button", (lit, p.lines()))
    h.resize(p.window, 600, 400)
    h.still(p.window)
    size = h.size(p.window)
    p.press("long")
    p.picture("long")
    p.done()
    x, y = p.middle("long")
    # Down along its rows, for as long as the room shows something there, past the window's edge.
    while h.shown(p.window, x + 10, y + 10) and "over L23" not in p.lines():
        y += 10
        h.move(p.window, x + 10, y, steps=1)
        time.sleep(0.03)
    h.check(p.heard("over L23", 1) is not None, name + ": a menu longer than its window is swept to its last row", (y, h.windows[p.window], p.lines()[-2:]))
    p.picture("long-end")
    h.press(p.window, x + 10, y)
    h.check(p.heard("chose") == "L23", name + ": which is chosen by a press", p.lines()[-2:])
    h.still(p.window)
    is_ = h.windows[p.window]
    h.check(h.size(p.window) == size == (is_["width"], is_["height"]), name + ": and then the window is its picture again", is_)
    p.end()


def dialogs(h, name):
    """A dialog answered by Enter, after which the keys are as before; a file chosen; a second window."""
    p = Program(h, name)

    def ask(row):
        before = set(h.windows)
        p.file(row)
        h.key(p.window, "enter")
        return h.another(before)

    asks = ask(1)
    if h.check(asks, name + ": a dialog opens"):
        h.picture(asks, name + "-dialog")
        h.check(h.size(asks) < (600, 400), name + ": and is of its own size", h.size(asks))
        p.done()
        h.key(asks, "enter")
        h.check(p.heard("answered") == "yes", name + ": Enter answers it", p.lines())
        h.until(lambda: not h.windows[asks]["open"])
        p.press("entry")
        p.done()
        h.type(p.window, "abc")
        h.check(p.last("entry") == "'abc'", name + ": and what is typed next is that alone", p.lines())
    asks = ask(2)
    if h.check(asks, name + ": a file chooser opens"):
        time.sleep(0.5)
        h.type(asks, "/tmp/home/file1.txt")
        h.still(asks)
        h.picture(asks, name + "-chooser")
        p.done()
        h.key(asks, "enter")
        if h.windows[asks]["open"] and not p.heard("file", 1):
            h.key(asks, "enter")
        h.check(p.heard("file") == "/tmp/home/file1.txt", name + ": the file named is chosen", p.lines())
    other = ask(3)
    if h.check(other, name + ": a second window opens"):
        h.say({"Close": {"window": other}})
        h.check(h.until(lambda: not h.windows[other]["open"]) and p.window in h.open_ones(name), name + ": and closes by itself")
    p.end()


def typing(h, name):
    """Letters, characters that no key has, the clipboard out and in."""
    p = Program(h, name)
    p.press("entry")
    words = "Hello, W\u00e9\u65e5\U0001F600!"
    h.type(p.window, words)
    h.check(p.last("entry") == repr(words), name + ": what is typed is what arrives", p.last("entry"))
    # (Tk 8 hands out a character beyond the first 65536 as the two halves of UTF-16, which is no text; and what it pastes is beside what is selected.)
    all_ = "ctrl+/" if name == "tk" else "ctrl+a"
    if name == "tk":
        words = words.replace("\U0001F600", "")
        h.key(p.window, all_, "backspace")
        h.type(p.window, words)
    h.key(p.window, all_, "ctrl+c")
    h.check(h.until(lambda: h.copied().get("text") == words, 5), name + ": what is copied is on the session's clipboard", (h.copied(), h.taken()))
    h.copy(text="from the session \u00fc".encode())
    p.done()
    h.key(p.window, all_, *["backspace"] * (name == "tk"), "ctrl+v")
    h.until(lambda: p.last("entry", 0.1) == repr("from the session \u00fc"), 5)
    h.check(p.last("entry") == repr("from the session \u00fc"), name + ": what the session copied is pasted", p.lines())
    p.picture("typed")
    p.end()


def pictures(h, name):
    """A picture copied there, and two of the session's pasted there: a small one, and a large one over a link of 8 MB a second."""
    p = Program(h, name)
    p.press("button")
    h.key(p.window, "f5")
    h.until(lambda: "image/png" in h.copied().get("mime_types", []), 5)
    taken = h.taken("image/png") or b""
    h.check(taken[16:24] == struct.pack(">II", 640, 400), name + ": a picture copied there is the session's to paste", (h.copied(), len(taken)))
    for size, rate, what in (((320, 200), 0, "a small picture"), ((2600, 1900), 8, "one of 15 MB")):
        h.copy(png=png(*size), rate=rate)
        p.done()
        h.key(p.window, "f6")
        began = time.time()
        h.check(p.heard("pasted", 20) == "%d %d" % size, "%s: %s of the session's is pasted" % (name, what), (p.lines(), round(time.time() - began, 1)))
    p.press("entry")
    p.done()
    h.type(p.window, "x")
    h.check(p.last("entry") == "'x'", name + ": and it goes on", p.lines())
    p.end()


def png(width, height):
    """A picture that nothing makes smaller: of noise."""
    part = lambda kind, data: struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))
    rows = b"".join(b"\0" + os.urandom(width * 3) for _ in range(height))
    return b"\x89PNG\r\n\x1a\n" + part(b"IHDR", struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0)) + part(b"IDAT", zlib.compress(rows, 1)) + part(b"IEND", b"")


def wheel(h, name):
    """Notch by notch, the first as the pointer has just come, one as it has moved, and one back; and a finger."""
    p = Program(h, name)
    place = lambda: float(p.last("scrolled", 0.3) or 0)
    p.press("button")
    h.move(p.window, *p.middle("text"))
    at = [0.0]
    for notch in (1, 1, 1, -1):
        if len(at) == 3:
            h.move(p.window, *p.middle("text", 0.4))
        h.scroll(p.window, notch)
        at.append(place())
    h.check(at[1] > 0, name + ": the first notch of the wheel scrolls, where the pointer has just come", at)
    h.check(at[1] < at[2] < at[3], name + ": and so does every other, where it has moved a little too", at)
    h.check(abs(at[4] - at[2]) < 1.1, name + ": and one back is one of them", at)
    for _ in range(10):
        h.input(p.window, {"FingerScroll": {"horizontal": 0.0, "vertical": 6.0}}, 0.012)
    h.input(p.window, "ScrollStop")
    h.check(place() > at[4], name + ": a finger scrolls on", p.lines()[-3:])
    p.end()


def drag(h, name):
    """Within a window; the program is used on as before after it."""
    p = Program(h, name)
    p.done()
    h.drag(p.window, p.middle("drag"), p.middle("drop"))
    h.check(p.heard("dropped") == "dragged", name + ": what is dragged arrives where it is let go of", p.lines())
    h.check(p.heard("the drag ended") is not None, name + ": and who gave it hears that it is over", p.lines())
    p.press("entry")
    p.done()
    h.type(p.window, "z")
    h.check(p.last("entry") == "'z'", name + ": the pointer and the keys are as before", p.lines())
    p.end()


def apart(h, pair):
    """Of two X11 programs, which have one screen there: what is done in the window of the one is not done in the other's."""
    a, b = (Program(h, name) for name in pair.split("-"))
    # A menu hangs in the first; in the second a place is pressed that the menu is at in the first.
    a.press("long")
    a.picture("open")
    a.done()
    place = a.middle("long")[0] + 10, b.middle("entry")[1]
    h.press(b.window, *place)
    h.check(a.heard("chose", 1) is None, "%s: a press in %s chooses nothing of a menu in %s" % (pair, b.name, a.name), a.lines())
    h.press(b.window, *place)
    b.done()
    h.type(b.window, "x")
    h.check(b.last("entry") == "'x'", "%s: and %s is typed into" % (pair, b.name), b.lines())
    # It has the keyboard, and the wheel is turned over the other.
    a.done(), b.done()
    h.move(a.window, *a.middle("text"))
    h.scroll(a.window, 4)
    h.check(a.last("scrolled") and not b.last("scrolled"), "%s: the wheel is of the window that it is turned over" % pair, (a.lines(), b.lines()))
    a.end(), b.end()


TEXT, HAND = ("text", "xterm", "ibeam"), ("pointer", "hand1", "hand2", "pointing_hand")
DIVIDER = ("col-resize", "split_h", "ew-resize", "sb_h_double_arrow", "sb_v_double_arrow", "ns-resize")


def shapes(h, name):
    """What the pointer looks like over a field, a link, a divider and a button, and with something dragged."""
    from e2e_png import near, read_png
    p = Program(h, name)
    h.resize(p.window, 600, 400)
    h.still(p.window)
    for part, what, names in (("entry", "a text field", TEXT), ("link", "a link", HAND), ("split", "a divider", DIVIDER), ("button", "a button, an arrow: the session's own", ("own",))):
        if name == "tk" and part == "link":
            continue
        h.move(p.window, *p.middle(part))
        looks = h.shape(*names)
        h.check(looks & set(names), "%s: over %s" % (name, what), looks)
        h.pointer("%s-over-%s" % (name, part))

    def dragged(when):
        """How much is to be seen of what is dragged, which is 40 by 20 pixels of one colour: at the pointer, or by X11, where it is a window of the
        application's own, in the picture of the window."""
        pictures = [h.pointer("%s-%s-pointer" % (name, when)), p.picture(when)]
        return [sum(near(pixel, (200, 0, 120), 40) for row in read_png(picture)[2] for pixel in row) if picture else 0 for picture in pictures]

    if name != "tk" and shutil.which("ffmpeg"):
        seen = []
        h.drag(p.window, p.middle("drag"), p.middle("drop"), held=lambda: seen.extend(dragged("dragging")))
        # (The pointer itself lies over a part of it.)
        h.check(500 < seen[name.endswith("x")] < 1000, name + ": what is dragged hangs from the pointer", seen)
        h.check(sum(dragged("dragged")) < 20, name + ": and is gone once it is let go of", h.shape("own"))
    p.end()


def sizes(h, name):
    """Sizes the room gives it, the whole screen, maximised; closing it."""
    p = Program(h, name)
    for size in ((1900, 1100), (902, 704), (700, 500)):
        h.check(h.resize(p.window, *size), "%s: it becomes %dx%d" % ((name,) + size), h.size(p.window))
    p.picture("sized")
    for key, what in (("f11", "the whole screen"), ("f9", "maximised")):
        if name == "tk":
            break
        p.done()
        h.key(p.window, key)
        h.still(p.window)
        size = h.size(p.window)
        h.check(size >= (700, 500) and size[0] - 20 <= p.content()[0] and size[1] - 90 <= p.content()[1] <= size[1], "%s: %s, it fills its window" % (name, what), (p.content(), size))
        p.picture(key)
        h.key(p.window, key)
        h.still(p.window)
        h.check(h.size(p.window) == (700, 500), "%s: and it is as it was again" % name, h.size(p.window))
    h.say({"Close": {"window": p.window}})
    h.check(h.until(lambda: not h.open_ones(name)), name + ": it closes", h.open_ones(name))


def game(h, name):
    """SDL: the whole screen from a smaller window, the mouse's own movement, a key that is held."""
    from e2e_png import near, read_png
    p = Program(h, name)

    def fills(what):
        picture = p.picture(what.replace(" ", "-"))
        if not picture:
            return h.note("       %s: no picture of it can be looked at here" % name)
        width, height, rows = read_png(picture)
        corners = [rows[y][x] for x in (20, width - 20) for y in (20, height - 20)]
        h.check(all(near(c, (255, 204, 0), 40) for c in corners), "%s: %s, its picture fills its window (%dx%d)" % (name, what, width, height), corners)

    fills("as it opens")
    for what in ("the whole screen", "a window again"):
        h.key(p.window, "f11")
        time.sleep(0.6)
        fills(what)
    p.done()
    h.input(p.window, {"Key": {"code": KEYS["a"], "pressed": True}}, 0.6)
    h.input(p.window, {"Key": {"code": KEYS["a"], "pressed": False}}, 0.3)
    said = [line.strip() for line in p.lines()]
    h.check(said.count("key A") == 1 and said.count("text a") == 1 + said.count("key A again") > 2, name + ": a key that is held repeats and stops", said)
    h.move(p.window, 200, 200)
    h.key(p.window, "f9", after=0.3)
    p.done()
    h.move(p.window, 230, 190, steps=1)
    h.check(p.heard("moved by") == "30 -10", name + ": a game that turns by the mouse hears how far it went", p.lines())
    p.end()


def page(h, name):
    """A page in an application's window of Chrome's: a list, a question, typing and pasting, the wheel, dragging, the whole screen."""
    before = set(h.windows)
    h.say({"Launch": {"app": name}})
    window = h.another(before, 40)
    if not h.check(window is not None, name + ": its window opens"):
        return
    title = lambda: h.windows[window]["title"].split(" - ")[0]
    count = lambda: int(title().split(":")[0]) if ":" in title() else 0

    def says(what, *does):
        was = count()
        for one in does:
            one()
        h.until(lambda: count() > was and title().split(": ", 1)[1].startswith(what), 4)
        return h.check(count() > was and title().split(": ", 1)[1].startswith(what), "%s: %s" % (name, what), title())

    h.until(lambda: title() == "up", 10)
    h.still(window)
    h.picture(window, name)
    for what, at, names in (("a text field", (200, 80), TEXT), ("a link", (310, 15), HAND), ("the page", (300, 250), ("own",))):
        h.move(window, *at)
        looks = h.shape(*names)
        h.check(looks & set(names), "%s: over %s the pointer is %s" % (name, what, names[0]), looks)
    says("chose choice 2", lambda: h.press(window, 90, 20), lambda: h.picture(window, name + "-list"), lambda: h.key(window, "down", "down", "enter", after=0.15))
    says("answered true", lambda: h.press(window, 230, 20, after=0.8), lambda: h.picture(window, name + "-question"), lambda: h.key(window, "enter"))
    says('text "Hello \u00e9\u65e5\U0001F600"', lambda: h.press(window, 200, 80), lambda: h.type(window, "Hello \u00e9\u65e5\U0001F600"))
    h.copy(text=b"from the session")
    says('text "from the session"', lambda: h.key(window, "ctrl+a", "ctrl+v"))
    says("dropped dragged", lambda: h.drag(window, (60, 160), (260, 160)))
    says("link", lambda: h.press(window, 330, 15))
    h.move(window, 300, 300)
    says("wheel 3", lambda: h.scroll(window, 3))
    h.kill(name)


# --- what there is to run, and on what ---

def python(program, *needs, x11=False):
    """One of the rig's own programs, where what it needs is installed."""
    check = subprocess.run([sys.executable, "-c", "; ".join(needs)], stdin=subprocess.DEVNULL, capture_output=True, env=dict(os.environ, LD_LIBRARY_PATH=""))
    if check.returncode:
        return None
    by = {"GDK_BACKEND": "x11", "QT_QPA_PLATFORM": "xcb", "SDL_VIDEODRIVER": "x11"} if x11 else {"SDL_VIDEODRIVER": "wayland"}
    return ["/usr/bin/env", *("%s=%s" % one for one in by.items()), sys.executable, "-I", os.path.join(PROGRAMS, program + ".py"), "%s/%s.log" % (HOME, program + "x" * x11)]


def chrome(x11=False):
    browser = next(filter(None, map(shutil.which, ("google-chrome", "chromium", "chromium-browser"))), None)
    return browser and [browser, "--no-sandbox", "--test-type", "--no-first-run", "--no-default-browser-check", "--password-store=basic", "--disable-features=OutdatedBuildDetector",
                        "--user-data-dir=%s/chrome%s" % (HOME, "x" * x11), "--ozone-platform=" + ("x11" if x11 else "wayland"), "--app=file://%s/page.html" % PROGRAMS]


GTK3 = ("import gi", "gi.require_version('Gtk', '3.0')", "from gi.repository import Gtk, GdkPixbuf")
QT6 = ("import PyQt6.QtWidgets",)
SDL2 = ("import ctypes", "ctypes.CDLL('libSDL2-2.0.so.0')")
APPLICATIONS = {
    "gtk3": lambda: python("gtk3", *GTK3),
    "gtk3x": lambda: python("gtk3", *GTK3, x11=True),
    "qt6": lambda: python("qt6", *QT6),
    "qt6x": lambda: python("qt6", *QT6, x11=True),
    "tk": lambda: python("tk", "import tkinter"),
    "sdl": lambda: python("sdl", *SDL2),
    "sdlx": lambda: python("sdl", *SDL2, x11=True),
    "chrome": chrome,
    "chromex": lambda: chrome(x11=True),
}
TOOLKITS = ["gtk3", "gtk3x", "qt6", "qt6x", "tk"]
CASES = {
    "menus": (menus, TOOLKITS),
    "dialogs": (dialogs, TOOLKITS),
    "typing": (typing, TOOLKITS),
    "pictures": (pictures, TOOLKITS[:4]),
    "wheel": (wheel, TOOLKITS),
    "drag": (drag, TOOLKITS[:4]),
    "apart": (apart, ["gtk3x-qt6x", "qt6x-gtk3x", "gtk3x-tk"]),
    "shapes": (shapes, TOOLKITS),
    "sizes": (sizes, TOOLKITS),
    "game": (game, ["sdl", "sdlx"]),
    "page": (page, ["chrome", "chromex"]),
}


def inside(a):
    sys.path.insert(0, os.path.dirname(ME))
    signal.signal(signal.SIGTERM, lambda *_: sys.exit("ended from outside"))
    wanted = {one for _, names in a["run"] for name in names for one in name.split("-")}
    there = {name: APPLICATIONS[name]() for name in APPLICATIONS if name in wanted}
    os.makedirs(HOME, mode=0o700, exist_ok=True)
    for n in range(3):
        open("%s/file%d.txt" % (HOME, n), "w").write("x")
    open(HOME + "/pic.png", "wb").write(png(640, 400))
    h = Host(a, {name: command for name, command in there.items() if command})
    try:
        for case, names in a["run"]:
            for name in names:
                missing = [one for one in name.split("-") if not there[one]]
                if missing:
                    h.note(" skip ", "%s:%s, as %s is not installed here" % (case, name, " and ".join(missing)))
                    continue
                h.note("%s:%s" % (case, name))
                try:
                    CASES[case][0](h, name)
                except Exception as e:  # One program that is not there any more is no reason to leave the next ones out.
                    at = e.__traceback__
                    while at.tb_next:
                        at = at.tb_next
                    h.check(False, "%s:%s" % (case, name), "%s: %s (line %d)" % (type(e).__name__, e, at.tb_lineno))
                    for one in name.split("-"):
                        h.kill(one)
    finally:
        h.end()
        for log in os.listdir(HOME):
            if log.endswith(".log"):
                shutil.copy(os.path.join(HOME, log), a["out"])
    h.note("all is well" if not h.failed else "%d FAILED" % h.failed)
    sys.stdout.flush()
    os._exit(min(h.failed, 1))


def main():
    if sys.argv[1:2] == ["--inside"]:
        return inside(json.loads(sys.argv[2]))
    p = argparse.ArgumentParser(description=__doc__.split("\n\n")[0], epilog="cases: " + "; ".join("%s (%s)" % (c, ", ".join(on)) for c, (_, on) in CASES.items()))
    p.add_argument("programs", nargs="?", default="target/debug")
    p.add_argument("--host")
    p.add_argument("--only", nargs="+", default=list(CASES), metavar="CASE[:PROGRAM,...]")
    p.add_argument("--out")
    p.add_argument("--list", action="store_true")
    a = p.parse_args()
    if a.list:
        for case, (does, names) in CASES.items():
            print("%-8s %s\n         on %s" % (case, does.__doc__.strip(), ", ".join(names)))
        return 0
    run = []
    for one in a.only:
        case, _, names = one.partition(":")
        if case not in CASES or any(part not in APPLICATIONS for name in filter(None, names.split(",")) for part in name.split("-")):
            p.error("there is no " + one)
        run.append((case, names.split(",") if names else CASES[case][1]))
    sys.path.insert(0, os.path.dirname(ME))
    from scratch_dir import scratch
    out = os.path.realpath(a.out or scratch("host-programs-e2e"))
    os.makedirs(out, exist_ok=True)
    programs = os.path.realpath(a.programs)
    host = os.path.realpath(a.host or os.path.join(programs, "spatiand-host"))
    os.environ.setdefault("XDG_RUNTIME_DIR", "/run/user/%d" % os.getuid())
    limit = ["systemd-run", "--user", "--scope", "-q", "-p", "MemoryMax=8G", "-p", "MemorySwapMax=0", "--"]
    if not os.path.exists(os.path.join(os.environ["XDG_RUNTIME_DIR"], "systemd/private")):
        limit = []  # The user's manager is not reached from this runtime folder: whoever gave it sets the limit.
    box = ["bwrap", "--unshare-all", "--die-with-parent", "--clearenv", "--ro-bind", "/", "/", "--dev", "/dev", "--dev-bind", "/dev/dri", "/dev/dri",
           "--proc", "/proc", "--tmpfs", "/run", "--tmpfs", "/tmp", "--tmpfs", os.path.realpath(os.path.expanduser("~")), "--tmpfs", "/media", "--tmpfs", "/mnt"]
    for folder in {programs, os.path.dirname(host), os.path.dirname(ME), *map(os.path.realpath, filter(None, LIBRARIES.split(":")))}:
        box += ["--ro-bind", folder, folder]
    box += ["--bind", out, out]
    for name, value in {"PATH": "/usr/bin:/bin", "LANG": "C.UTF-8", "LD_LIBRARY_PATH": LIBRARIES, "USER": "somebody", "LOGNAME": "somebody", "SHELL": "/bin/sh"}.items():
        box += ["--setenv", name, value]
    code = subprocess.run(limit + box + [sys.executable, "-I", ME, "--inside", json.dumps({"programs": programs, "host": host, "out": out, "run": run})]).returncode
    print("pictures and logs are in", out)
    return code


if __name__ == "__main__":
    sys.exit(main())
