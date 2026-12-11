#!/usr/bin/env python3
"""Copy and paste every way round inside one spatiand-host, with nobody in a headset.

    tools/host-clipboard-matrix.py <spatiand-host binary> [--only name,name]

Starts a second host sealed off from the real one (bwrap: its own /tmp, runtime folder and
home, no network; the home and the host's log in a folder on disk, tools/scratch_dir.py), and in it copies with one of four parties and pastes with each of the others:

    session   the host's control socket: `offer <text>` holds text as a session's announcement
              would, `clipboard` pastes as the host itself does for a session
    x11       xclip, an X11 application through Xwayland
    probe     tools/xpaste-probe.c, which asks three ways in turn as SpatiWorld does
    wayland   wl-copy and wl-paste

Needs bwrap, xclip, wl-clipboard and a C compiler. Exits 0 only if every case passed.
"""
import os, socket, subprocess, sys, time, tempfile, shutil, zlib, struct

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
from scratch_dir import done, scratch  # noqa: E402  (a rig's files go on disk, not in /tmp's memory)

def sealed(argv):
    """Run this script again inside the sandbox."""
    work = tempfile.mkdtemp(prefix="hcm-", dir=scratch("host-clipboard-matrix"))
    probe = os.path.join(work, "xpaste-probe")
    subprocess.check_call(["cc", "-o", probe, os.path.join(HERE, "xpaste-probe.c"), "-lX11"])
    cmd = ["bwrap", "--dev-bind", "/", "/", "--tmpfs", "/tmp", "--tmpfs", "/run/user/%d" % os.getuid(),
           "--bind", work, work, "--unshare-net", "--unshare-ipc", "--die-with-parent",
           sys.executable, os.path.abspath(__file__), "--inside", work] + argv
    code = subprocess.call(cmd)
    log = os.path.join(work, "host.log")
    if code != 0 and os.path.exists(log):
        keep = os.path.join(os.getcwd(), "host-clipboard-matrix.log")
        shutil.copy(log, keep)
        print("the host's log:", keep)
    done(work)
    return code

class Host:
    def __init__(self, binary, work):
        run = "/run/user/%d" % os.getuid()
        home = os.path.join(work, "home")
        os.makedirs("/tmp/.X11-unix", mode=0o1777); os.chmod("/tmp/.X11-unix", 0o1777)
        os.makedirs(home + "/.config"); os.makedirs(home + "/.local/share")
        self.env = dict(os.environ, XDG_RUNTIME_DIR=run, HOME=home, XDG_CONFIG_HOME=home + "/.config",
                        XDG_DATA_HOME=home + "/.local/share", RUST_LOG="info")
        for k in ("DISPLAY", "WAYLAND_DISPLAY"): self.env.pop(k, None)
        self.proc = subprocess.Popen([binary], env=self.env, stdout=open(os.path.join(work, "host.log"), "w"), stderr=subprocess.STDOUT)
        self.control = os.path.join(run, "spatiand-host", "control")
        for _ in range(100):
            if os.path.exists(self.control) and os.listdir("/tmp/.X11-unix"): break
            time.sleep(0.1)
        else: raise SystemExit("the host did not start")
        time.sleep(1.5)
        self.env["DISPLAY"] = ":" + os.listdir("/tmp/.X11-unix")[0].lstrip("X")
        self.env["WAYLAND_DISPLAY"] = next(n for n in os.listdir(run) if n.startswith("wayland-") and not n.endswith(".lock"))
        self.work = work
        self.owners = []
        self.seen = set()

    def ask(self, line, wait=8):
        s = socket.socket(socket.AF_UNIX); s.connect(self.control); s.settimeout(wait)
        s.sendall(line.encode() + b"\n"); got = b""
        try:
            while True:
                part = s.recv(1 << 20)
                if not part: break
                got += part
                last = got.rstrip(b"\n").split(b"\n")[-1]
                if got.endswith(b"\n") and last.startswith((b"text ", b"done", b"failed", b"end")): break
        except socket.timeout: pass
        s.close(); return got.decode("utf-8", "replace")

    def windows(self):
        return {int(l.split()[1]) for l in self.ask("list").split("\n") if l.startswith("window ")}

    def give_keyboard(self, proc, wait=4.0):
        """wl-copy and wl-paste open a small window and wait for the keyboard, as any Wayland
        program must before it may copy or paste; give it a tap of Shift, as a wearer's key."""
        until = time.time() + wait
        while time.time() < until and proc.poll() is None:
            for w in self.windows() - self.seen:
                self.ask("input %d keycode 42 1" % w); self.ask("input %d keycode 42 0" % w)
            time.sleep(0.15)

    # -- copying
    def copy(self, who, data, kind="text/plain;charset=utf-8", primary=False):
        if who == "session":
            assert self.ask("offer " + data.decode()).strip() == "done"
        elif who == "x11":
            target = "UTF8_STRING" if kind.startswith("text/") else kind
            p = subprocess.Popen(["xclip", "-selection", "primary" if primary else "clipboard", "-t", target, "-i", "-quiet"],
                                 env=self.env, stdin=subprocess.PIPE, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
            p.stdin.write(data); p.stdin.close(); self.owners.append(p)
        elif who == "wayland":
            p = subprocess.Popen(["wl-copy", "--foreground", "-t", kind] + (["--primary"] if primary else []),
                                 env=self.env, stdin=subprocess.PIPE, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
            p.stdin.write(data); p.stdin.close(); self.owners.append(p)
            self.seen = self.windows(); self.give_keyboard(p, wait=1.5)
        time.sleep(0.6)

    # -- pasting: bytes, or None for "nothing came"
    def paste(self, who, kind="text/plain;charset=utf-8", primary=False, target=None):
        try:
            if who == "session":
                got = self.ask("clipboard")
                for line in got.split("\n"):
                    if line.startswith("text "): return unescape(line[5:])
                return None
            if who == "x11":
                t = target or ("UTF8_STRING" if kind.startswith("text/") else kind)
                r = subprocess.run(["xclip", "-selection", "primary" if primary else "clipboard", "-t", t, "-o"],
                                   env=self.env, capture_output=True, timeout=10)
                return r.stdout if r.returncode == 0 else None
            if who == "wayland":
                self.seen = self.windows()
                p = subprocess.Popen(["wl-paste", "-n", "-t", kind] + (["--primary"] if primary else []),
                                     env=self.env, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
                import threading
                threading.Thread(target=self.give_keyboard, args=(p,), daemon=True).start()
                try:
                    out, _ = p.communicate(timeout=10)
                except subprocess.TimeoutExpired:
                    p.kill(); p.communicate(); raise
                return out if p.returncode == 0 else None
            if who == "probe":
                r = subprocess.run([os.path.join(self.work, "xpaste-probe"), "3"], env=self.env, capture_output=True, timeout=30)
                return r.stdout if r.returncode == 0 else b"PROBE FAILED: " + r.stdout[-300:]
        except subprocess.TimeoutExpired:
            return b"TIMED OUT"

    def drop_owners(self):
        for p in self.owners:
            p.kill(); p.wait()
        self.owners = []

def unescape(s):
    from urllib.parse import unquote_to_bytes
    return unquote_to_bytes(s.strip())

def png(n):
    raw = b"".join(b"\0" + bytes((x * 7 + y) & 255 for x in range(n * 3)) for y in range(n))
    def chunk(t, d): return struct.pack(">I", len(d)) + t + d + struct.pack(">I", zlib.crc32(t + d))
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", n, n, 8, 2, 0, 0, 0)) + chunk(b"IDAT", zlib.compress(raw, 0)) + chunk(b"IEND", b"")

def inside(work, binary, only):
    host = Host(binary, work)
    results = []
    def check(name, got, want):
        ok = got == want if not callable(want) else want(got)
        show = "" if ok else "   got %s%r" % ("%d bytes: " % len(got) if got else "", (got[:60] + b"...") if got and len(got) > 60 else got)
        results.append((name, ok)); print(("ok    " if ok else "FAIL  ") + name + show, flush=True)
    def wanted(name): return not only or any(o in name for o in only)
    n = [0]
    def token(extra=""):
        n[0] += 1; return ("clip%04d%s" % (n[0], extra)).encode()

    parties = ["session", "x11", "wayland"]
    try:
        # 1. plain text, every copier to every paster, three pastes each (the first paste was
        #    the only one that worked from a session to X11, 2026-11-30)
        for src in parties:
            for dst in parties + ["probe"]:
                name = "text %s -> %s" % (src, dst)
                if not wanted(name): continue
                t = token(); host.copy(src, t)
                if dst == "probe":
                    check(name, host.paste("probe"), lambda g, t=t: g is not None and g.count(t) >= 3 and b"FAILED" not in g)
                else:
                    for i in range(3):
                        check("%s, paste %d" % (name, i + 1), host.paste(dst), t)
                host.drop_owners()
        # 2. a copy right after another party's: the newest wins
        for first in parties:
            for second in parties:
                if first == second: continue
                name = "newest wins: %s then %s" % (first, second)
                if not wanted(name): continue
                a, b = token("a"), token("b")
                host.copy(first, a); host.copy(second, b)
                for dst in parties:
                    check("%s, pasted by %s" % (name, dst), host.paste(dst), b)
                host.drop_owners()
        # 3. text that is not ASCII, and the old X11 forms of it
        if wanted("unicode"):
            u = "héllo → 世界 😀 clip".encode()
            for src in parties:
                host.copy(src, u)
                for dst in parties:
                    check("unicode %s -> %s" % (src, dst), host.paste(dst), u)
                if src != "x11":
                    check("unicode %s -> x11 as STRING is not garbage" % src, host.paste("x11", target="STRING"),
                          lambda g: g is not None and b"clip" in g)
                    check("unicode %s -> x11 TARGETS names UTF8_STRING" % src, host.paste("x11", target="TARGETS"),
                          lambda g: g is not None and b"UTF8_STRING" in g)
                host.drop_owners()
        # 4. long text: past what one X11 property carries, so it goes in pieces (INCR)
        if wanted("long"):
            for size in (100_000, 1_000_000):
                big = (b"%07d " % size) + bytes(97 + (i * 7) % 26 for i in range(size))
                for src in parties:
                    if src == "session" and size > 200_000: continue
                    host.copy(src, big); time.sleep(0.5)
                    for dst in parties:
                        got = host.paste(dst)
                        check("long %d %s -> %s" % (size, src, dst), got, lambda g, big=big: g == big)
                    host.drop_owners()
        # 5. a picture
        if wanted("picture"):
            pic = png(200)
            for src in ("x11", "wayland"):
                host.copy(src, pic, kind="image/png")
                for dst in ("x11", "wayland"):
                    check("picture %s -> %s" % (src, dst), host.paste(dst, kind="image/png"), lambda g: g == pic)
                host.drop_owners()
        # 6. the middle-click selection. The host leaves it alone on purpose (it changes with
        #    every drag over text; see Host::new_selection), so only what X11 does by itself is
        #    looked at: it works between X11 applications and does not disturb the clipboard.
        if wanted("primary"):
            t = token("p"); c = token("c")
            host.copy("x11", c); host.copy("x11", t, primary=True)
            check("primary x11 -> x11", host.paste("x11", primary=True), t)
            for dst in parties:
                check("primary x11 leaves the clipboard for %s" % dst, host.paste(dst), c)
            host.drop_owners()
        # 7. whoever copied has gone: a paste ends, it does not hang or give the old text
        if wanted("gone"):
            for src in ("x11", "wayland"):
                t = token("g"); host.copy(src, t); host.drop_owners(); time.sleep(0.5)
                for dst in parties:
                    began = time.time(); got = host.paste(dst)
                    check("copier gone (%s), paste by %s ends soon with nothing" % (src, dst), got,
                          lambda g: (g is None or g == b"") and time.time() - began < 9)
        # 8. the host is still there
        check("the host is still running", host.proc.poll(), None)
    finally:
        host.drop_owners(); host.proc.terminate()
    bad = [n for n, ok in results if not ok]
    print("\n%d of %d passed" % (len(results) - len(bad), len(results)))
    for b in bad: print("  failed:", b)
    return 1 if bad else 0

if __name__ == "__main__":
    args = sys.argv[1:]
    if args and args[0] == "--inside":
        work, binary = args[1], args[2]
        only = args[4].split(",") if len(args) > 4 and args[3] == "--only" else []
        sys.exit(inside(work, binary, only))
    if not args: sys.exit(__doc__)
    args[0] = os.path.abspath(args[0])
    sys.exit(sealed(args))
