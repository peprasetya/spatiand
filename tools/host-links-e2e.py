#!/usr/bin/env python3
"""A link an application on a host opens, end to end: to the device, or kept on the host.

    tools/host-links-e2e.py <folder of the debug programs> [--only name,name] [--keep]

The folder holds spatiand-host, spatiand-host-open, spatiand (the room) and
examples/probe-session (cargo build -p spatiand-host -p ... -- one cargo go each: see
tools/check-own-wayland.sh). spatiand-host needs Spatiand's FFmpeg found: run this with the
LD_LIBRARY_PATH CI uses (tools/ci-deps.sh).

Everything runs sealed off from the machine's own (bwrap: its own /tmp, runtime folder, process
numbers and network, the homes in a folder on disk, tools/scratch_dir.py), so it is safe beside
the owner's host and room:

    a host     spatiand-host on a port of its own, a made-up catalogue, a made-up default browser
               (an entry in a data folder and the home's mimeapps.list) and a recording xdg-open
               later on PATH that hands an address of the web on to the system's own xdg-open --
               which opens the made-up browser, so "kept on the host" is seen, not assumed
    rooms      the headless room (SPATIAND_BACKEND=headless, SPATIAND_HMD=null,
               SPATIAND_INPUT=off) attached as the session: one whose SpatiMesh is a stand-in
               that writes down what it was started with -- what arrived on the device -- and one
               with no SpatiMesh at all; and probe-session, a session that never says it opens
               links
    two apps   "linker" and "keeper" (SPATIAND_LINKS=here), started by the host: each runs the
               commands it is given, so xdg-open, Python's webbrowser and gio are real programs
               opening links inside an application the host started

Each case is pass or fail; it exits 0 only if every case passed. Its records and logs are kept in
the folder it says if anything failed (or with --keep).
"""
import json, os, shutil, signal, socket, subprocess, sys, tempfile, time

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
from scratch_dir import done, scratch  # noqa: E402  (a rig's files go on disk, not in /tmp's memory)

PORT = 48410
SECRET = "SECRET4242"  # in every link: no log may carry it


def sealed(argv):
    """Run this script again inside the sandbox."""
    keep = "--keep" in argv
    argv = [a for a in argv if a != "--keep"]
    # What is running already, for the record: nothing of it is touched, and nothing here can reach
    # it (its own network, process numbers and runtime folder).
    print("already running here:", subprocess.run(["pgrep", "-a", "spatiand"], capture_output=True, text=True).stdout.strip() or "nothing")
    work = tempfile.mkdtemp(prefix="hle-", dir=scratch("host-links-e2e"))
    uid = os.getuid()
    cmd = ["bwrap", "--dev-bind", "/", "/", "--tmpfs", "/tmp", "--tmpfs", "/run/user/%d" % uid,
           "--proc", "/proc", "--bind", work, work,
           # No gamepad of the sealed host's in the machine's own list of devices.
           "--ro-bind", "/dev/null", "/dev/uinput",
           "--unshare-net", "--unshare-ipc", "--unshare-pid", "--die-with-parent",
           sys.executable, "-I", os.path.abspath(__file__), "--inside", work] + argv
    code = subprocess.call(cmd)
    if code == 0 and not keep:
        done(work)
    else:
        print("kept for a look:", work)
    return code


def write(path, text, mode=None):
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "w") as f:
        f.write(text)
    if mode:
        os.chmod(path, mode)


# The application the host starts: it writes down its environment, then runs each command it is
# given (one JSON object a line, on a pipe of its own) with that environment, as an application's
# own call of xdg-open would be, and writes down how it ended.
APP = r'''
import json, os, subprocess, sys, time
here = sys.argv[1]
os.makedirs(here, exist_ok=True)
pipe = os.path.join(here, "in")
if not os.path.exists(pipe):
    os.mkfifo(pipe)
with open(os.path.join(here, "env.json"), "w") as f:
    json.dump(dict(os.environ), f)
open(os.path.join(here, "ready"), "w").close()
while True:
    with open(pipe) as f:
        for line in f:
            asked = json.loads(line)
            env = dict(os.environ)
            for k, v in asked.get("env", {}).items():
                if v is None:
                    env.pop(k, None)
                else:
                    env[k] = v
            began = time.time()
            r = subprocess.run(asked["argv"], env=env, capture_output=True, text=True, timeout=60)
            with open(os.path.join(here, "done-%s.json" % asked["case"]), "w") as out:
                json.dump({"rc": r.returncode, "seconds": time.time() - began, "stderr": r.stderr[-2000:]}, out)
'''

# A program that writes down how it was started: one file a call, as several run at once.
RECORDER = r'''#!/usr/bin/env python3
import json, os, sys, time
kind, folder = %r, %r
record = {"argv": sys.argv[1:], "turn": os.environ.get("SPATIAND_LINKS_TURN"), "browser": os.environ.get("BROWSER"),
          "path": os.environ.get("PATH"), "data_dirs": os.environ.get("XDG_DATA_DIRS"),
          "socket": os.environ.get("SPATIAND_LINKS_SOCKET")}
name = os.path.join(folder, "%%s-%%d-%%d.json" %% (kind, os.getpid(), time.time_ns()))
with open(name + ".new", "w") as f:
    json.dump(record, f)
os.rename(name + ".new", name)
%s
'''


class Rig:
    def __init__(self, work, programs):
        self.work = work
        self.programs = programs
        self.uid = os.getuid()
        self.records = os.path.join(work, "records")
        os.makedirs(self.records)
        os.makedirs("/tmp/.X11-unix", mode=0o1777)
        os.chmod("/tmp/.X11-unix", 0o1777)
        self.procs = []
        self.cases = 0
        self.made_up_browser = os.path.join(work, "bin", "madeup-browser")
        write(self.made_up_browser, RECORDER % ("browser", self.records, ""), 0o755)
        # The host's own opener: after writing down, an address of the web goes on to the system's
        # xdg-open, which opens the made-up browser; anything else stops here.
        self.real_bin = os.path.join(work, "realbin")
        write(os.path.join(self.real_bin, "xdg-open"), RECORDER % ("host", self.records,
              'if sys.argv[1:] and sys.argv[1].startswith(("http://", "https://")):\n'
              '    os.execv("/usr/bin/xdg-open", ["xdg-open"] + sys.argv[1:])\n'), 0o755)
        self.mesh = os.path.join(work, "mesh")
        write(os.path.join(self.mesh, "run.sh"), RECORDER % ("device", self.records, ""), 0o755)

        # The host's home.
        self.host_home = os.path.join(work, "host-home")
        self.sysdata = os.path.join(work, "sysdata")
        write(os.path.join(self.sysdata, "applications", "madeup-browser.desktop"),
              "[Desktop Entry]\nType=Application\nName=Made-up Browser\nExec=%s %%u\n"
              "MimeType=x-scheme-handler/http;x-scheme-handler/https;text/html;\n" % self.made_up_browser)
        write(os.path.join(self.host_home, ".config", "mimeapps.list"),
              "[Default Applications]\nx-scheme-handler/http=madeup-browser.desktop\n"
              "x-scheme-handler/https=madeup-browser.desktop\n")
        self.host_env = self.base_env(self.host_home, "/run/user/%d" % self.uid)
        self.host_env.update({
            "PATH": "%s:/usr/local/bin:/usr/bin:/bin" % self.real_bin,
            "XDG_DATA_DIRS": "%s:/usr/local/share:/usr/share" % self.sysdata,
            "BROWSER": self.made_up_browser,
        })
        self.host_fp = self.fingerprint(self.host_env)
        apps = []
        for app, extra in (("linker", ""), ("keeper", 'env = [["SPATIAND_LINKS", "here"]]\n')):
            apps.append('[[app]]\nid = "%s"\nname = "%s"\nexec = "%s"\nargs = ["-I", "%s", "%s"]\n%s' % (
                app, app.title(), sys.executable, os.path.join(work, "app.py"), os.path.join(work, app), extra))
        write(os.path.join(self.host_home, ".config", "spatiand-host", "apps.toml"), "\n".join(apps))
        write(os.path.join(work, "app.py"), APP)
        self.host_log = os.path.join(work, "host.log")
        open(self.host_log, "w").close()
        self.control = "/run/user/%d/spatiand-host/control" % self.uid
        self.host = None
        self.rooms = {}
        # Every device's certificate, trusted before the host starts: it reads its list again only
        # once a second, and a device that came sooner would be refused.
        for name in ("keeps", "opens"):
            home = os.path.join(work, "room-" + name)
            self.identity("room-" + name, os.path.join(home, ".config", "spatiand"))
            write(os.path.join(home, ".config", "spatiand", "prefs.toml"),
                  '[[remote]]\nhost = "127.0.0.1:%d"\nfingerprint = "%s"\n' % (PORT, self.host_fp))
        self.identity("probe", os.path.join(work, "probe-tmp", "spatiand-probe-session"))

    def base_env(self, home, runtime):
        env = {k: v for k, v in os.environ.items() if k not in (
            "DISPLAY", "WAYLAND_DISPLAY", "BROWSER", "XDG_CURRENT_DESKTOP", "XDG_SESSION_DESKTOP", "DESKTOP_SESSION",
            "KDE_FULL_SESSION", "GNOME_DESKTOP_SESSION_ID", "DBUS_SESSION_BUS_ADDRESS", "XDG_DATA_DIRS", "XDG_CONFIG_DIRS",
            "SPATIAND_ASSIST_KEY", "SPATIAND_CHROMIUM", "SPATIAND_LINKS") and not k.startswith("SPATIAND_LINKS_")}
        os.makedirs(runtime, mode=0o700, exist_ok=True)
        env.update({"HOME": home, "XDG_CONFIG_HOME": home + "/.config", "XDG_DATA_HOME": home + "/.local/share",
                    "XDG_CACHE_HOME": home + "/.cache", "XDG_RUNTIME_DIR": runtime, "SPATIAND_APPS_CONFIG": home + "/cfg",
                    "TMPDIR": os.path.join(self.work, "tmp"), "RUST_LOG": "info", "GTK_USE_PORTAL": "0"})
        os.makedirs(env["TMPDIR"], exist_ok=True)
        return env

    def fingerprint(self, env):
        out = subprocess.run([self.programs["spatiand-host"], "--fingerprint"], env=env, capture_output=True, text=True)
        return out.stdout.strip().split()[-1]

    def identity(self, name, into):
        """A certificate of its own, made by a host's own making of one, put where it is kept."""
        maker = self.base_env(os.path.join(self.work, "maker-" + name), "/run/user/%d/maker-%s" % (self.uid, name))
        fp = self.fingerprint(maker)
        os.makedirs(into, exist_ok=True)
        for f in ("identity.cert", "identity.key"):
            shutil.copy(os.path.join(maker["XDG_CONFIG_HOME"], "spatiand-host", f), os.path.join(into, f))
        subprocess.run([self.programs["spatiand-host"], "--trust", fp], env=self.host_env, capture_output=True, check=True)
        return fp

    # -- the host
    def start_host(self):
        self.host = subprocess.Popen([self.programs["spatiand-host"], "--port", str(PORT)], env=self.host_env,
                                     stdout=open(self.host_log, "a"), stderr=subprocess.STDOUT)
        self.procs.append(self.host)
        self.wait_log(self.host_log, "links: what the applications here open goes to", 40, "the host to be ready")
        for _ in range(100):
            if os.path.exists(self.control):
                break
            time.sleep(0.1)

    def ask(self, line, wait=8):
        s = socket.socket(socket.AF_UNIX)
        s.connect(self.control)
        s.settimeout(wait)
        s.sendall(line.encode() + b"\n")
        got = b""
        try:
            while not got.endswith(b"\n"):
                part = s.recv(1 << 16)
                if not part:
                    break
                got += part
        except socket.timeout:
            pass
        s.close()
        return got.decode("utf-8", "replace").strip()

    def launch(self, app):
        said = self.ask("launch " + app)
        assert said == "launched " + app, said
        for _ in range(100):
            if os.path.exists(os.path.join(self.work, app, "ready")):
                return
            time.sleep(0.1)
        raise SystemExit(app + " did not start")

    def app_env(self, app):
        return json.load(open(os.path.join(self.work, app, "env.json")))

    def run(self, app, case, argv, env=None, timeout=40):
        """Have `app` run `argv` and wait for it to end: how it ended."""
        self.cases += 1
        case = "%03d" % self.cases  # a file's name, whatever the case is called
        with open(os.path.join(self.work, app, "in"), "w") as f:
            f.write(json.dumps({"case": case, "argv": argv, "env": env or {}}) + "\n")
        answer = os.path.join(self.work, app, "done-%s.json" % case)
        until = time.time() + timeout
        while time.time() < until:
            if os.path.exists(answer):
                time.sleep(0.05)
                return json.load(open(answer))
            time.sleep(0.05)
        return {"rc": None, "seconds": timeout, "stderr": "did not end"}

    # -- the rooms
    def start_room(self, name, spatimesh):
        home = os.path.join(self.work, "room-" + name)
        env = self.base_env(home, "/run/user/%d/room-%s" % (self.uid, name))
        env.update({"SPATIAND_BACKEND": "headless", "SPATIAND_HMD": "null", "SPATIAND_INPUT": "off", "SPATIAND_MEDIA_MUTE": "1"})
        if spatimesh:
            env["SPATIAND_CHROMIUM"] = self.mesh
        log = os.path.join(self.work, "room-%s.log" % name)
        room = subprocess.Popen([self.programs["spatiand"]], env=env, stdout=open(log, "a"), stderr=subprocess.STDOUT)
        self.procs.append(room)
        self.rooms[name] = (room, log)
        return room

    def stop(self, proc, wait=10):
        if proc.poll() is None:
            proc.terminate()
            try:
                proc.wait(timeout=wait)
            except subprocess.TimeoutExpired:
                proc.kill()
                proc.wait()

    def start_probe(self):
        tmp = os.path.join(self.work, "probe-tmp")
        env = self.base_env(os.path.join(self.work, "probe-home"), "/run/user/%d/probe" % self.uid)
        env["TMPDIR"] = tmp
        probe = subprocess.Popen([self.programs["probe-session"], "127.0.0.1:%d" % PORT, self.host_fp, "--seconds", "60"],
                                 env=env, stdout=open(os.path.join(self.work, "probe.log"), "w"), stderr=subprocess.STDOUT)
        self.procs.append(probe)
        return probe

    # -- reading
    def wait_log(self, path, words, seconds, what, after=0):
        until = time.time() + seconds
        while time.time() < until:
            if open(path, errors="replace").read()[after:].count(words):
                return True
            time.sleep(0.1)
        raise SystemExit("no %s: %r not in %s" % (what, words, path))

    def log_size(self, path):
        return len(open(path, errors="replace").read())

    def seen(self, kind):
        """What each recorder was started with, as (argv, record), in no order."""
        out = []
        for name in sorted(os.listdir(self.records)):
            if name.startswith(kind + "-") and name.endswith(".json"):
                record = json.load(open(os.path.join(self.records, name)))
                out.append(record)
        return out

    def with_url(self, kind, url):
        return [r for r in self.seen(kind) if url in r["argv"]]


def inside(work, folder, only):
    programs = {name: os.path.join(folder, name) for name in ("spatiand-host", "spatiand-host-open", "spatiand")}
    programs["probe-session"] = os.path.join(folder, "examples", "probe-session")
    for name, path in programs.items():
        if not os.access(path, os.X_OK):
            raise SystemExit("no %s at %s" % (name, path))
    rig = Rig(work, programs)
    results = []
    opener = os.path.realpath(programs["spatiand-host-open"])
    # The opener as the host names it: beside its own program, as that really is.
    named = os.path.join(os.path.dirname(os.path.realpath(programs["spatiand-host"])), "spatiand-host-open")

    def check(name, ok, detail=""):
        results.append((name, bool(ok)))
        print(("ok    " if ok else "FAIL  ") + name + ("" if ok or not detail else "   " + str(detail)[:600]), flush=True)

    def wanted(name):
        return not only or any(o in name for o in only)

    def url(case, extra=""):
        return "https://example.com/%s?code=%s%s" % (case, SECRET, extra)

    def settle(seconds=2.5):
        # For the room to take what the host sent and start SpatiMesh, and for a browser to start.
        time.sleep(seconds)

    def stays(name, link, argv=None, app="linker", env=None, browser=True):
        """A link kept on the host: the host's opener got it as it was asked, once, the device not."""
        done_ = rig.run(app, name, argv or ["xdg-open", link], env=env)
        settle()
        host = rig.with_url("host", link)
        device = rig.with_url("device", link)
        browsed = rig.with_url("browser", link)
        ok = done_["rc"] == 0 and len(host) == 1 and host[0]["argv"] == [link] and not device
        if browser:
            ok = ok and len(browsed) == 1
        check(name, ok, {"done": done_, "host": host, "device": device, "browser": browsed})
        return host

    def crosses(name, link, argv=None, env=None):
        done_ = rig.run("linker", name, argv or ["xdg-open", link], env=env)
        settle()
        device = rig.with_url("device", link)
        host = rig.with_url("host", link)
        browsed = rig.with_url("browser", link)
        check(name, done_["rc"] == 0 and len(device) == 1 and not host and not browsed,
              {"done": done_, "device": device, "host": host, "browser": browsed})

    try:
        rig.start_host()
        rig.launch("linker")
        rig.launch("keeper")

        # What the application was told.
        env = rig.app_env("linker")
        bin_ = "/run/user/%d/spatiand-host/links/bin" % rig.uid
        share = "/run/user/%d/spatiand-host/links/share" % rig.uid
        told = [
            env.get("PATH", "").startswith(bin_ + ":" + rig.real_bin + ":"),
            os.path.realpath(os.path.join(bin_, "xdg-open")) == opener,
            env.get("BROWSER") == named,
            env.get("XDG_DATA_DIRS") == share + ":" + rig.sysdata + ":/usr/local/share:/usr/share",
            env.get("SPATIAND_LINKS_BROWSER_WAS") == rig.made_up_browser,
            env.get("SPATIAND_LINKS_DATA_DIRS_WAS") == rig.sysdata + ":/usr/local/share:/usr/share",
            env.get("SPATIAND_LINKS_APP") == "linker",
            env.get("SPATIAND_LINKS_SOCKET") == rig.control,
        ]
        check("the application is handed the opener: PATH, BROWSER, XDG_DATA_DIRS and the opener's variables", all(told),
              (told, {k: env.get(k) for k in ("PATH", "BROWSER", "XDG_DATA_DIRS") + tuple(k for k in env if k.startswith("SPATIAND_LINKS"))}))
        stand_in = os.path.join(share, "applications", "madeup-browser.desktop")
        text = open(stand_in).read() if os.path.exists(stand_in) else ""
        check("the made-up default browser's entry is stood in for, by its id",
              ("Exec=%s %%u\n" % named) in text and "Name=Made-up Browser\n" in text, text)
        kept = rig.app_env("keeper")
        check("an entry with SPATIAND_LINKS=here is handed none of it",
              not kept.get("PATH", "").startswith(bin_) and kept.get("BROWSER") == rig.made_up_browser
              and not any(k.startswith("SPATIAND_LINKS_") for k in kept) and kept.get("XDG_DATA_DIRS", "").split(":")[0] != share,
              {k: kept.get(k) for k in ("PATH", "BROWSER", "XDG_DATA_DIRS")})

        if wanted("no session"):
            # Nobody attached yet.
            records = stays("no session attached: xdg-open of a link -> the host's own opener", url("no-session"))
            check("what the host's opener was given is the environment as it was (PATH, BROWSER, XDG_DATA_DIRS, a turn)",
                  records and records[0]["turn"] == "1" and records[0]["browser"] == rig.made_up_browser
                  and bin_ not in records[0]["path"] and share not in (records[0]["data_dirs"] or "") and records[0]["socket"] is None,
                  records)

        if wanted("never said"):
            mark = rig.log_size(rig.host_log)
            probe = rig.start_probe()
            rig.wait_log(rig.host_log, "session probe speaks version", 30, "the probe session", mark)
            time.sleep(1)
            stays("a session that never says it opens links (probe-session) -> the host", url("never-said"))
            rig.stop(probe)

        if wanted("opens none"):
            mark = rig.log_size(rig.host_log)
            room = rig.start_room("keeps", spatimesh=False)
            rig.wait_log(rig.host_log, "the session opens no links", 60, "the room with no SpatiMesh", mark)
            stays("a session with no SpatiMesh, which says it opens none -> the host", url("opens-none"))
            rig.stop(room)
            time.sleep(1)

        # The room with SpatiMesh (a stand-in): what it starts is what arrived on the device.
        mark = rig.log_size(rig.host_log)
        room = rig.start_room("opens", spatimesh=True)
        rig.wait_log(rig.host_log, "the session opens links: those the applications here open go to it", 60, "the room with SpatiMesh", mark)
        time.sleep(1)
        no_links_bin = "%s:/usr/local/bin:/usr/bin:/bin" % rig.real_bin
        if wanted("xdg-open"):
            crosses("xdg-open of a link -> the device", url("xdg-open", "&tab=1#top"))
        if wanted("BROWSER"):
            # With the host's xdg-open taken off PATH, so only BROWSER leads to the opener.
            link = url("browser-variable")
            crosses("Python's webbrowser, the BROWSER way -> the device", link,
                    [sys.executable, "-I", "-c", "import sys, webbrowser; sys.exit(0 if webbrowser.open(sys.argv[1]) else 1)", link],
                    env={"PATH": no_links_bin})
        if wanted("gio"):
            # Neither xdg-open nor BROWSER: only the stand-in entry leads to the opener.
            link = url("gio")
            crosses("gio open, the GIO way through the stand-in entry -> the device, the made-up browser not run", link,
                    ["gio", "open", link], env={"PATH": no_links_bin, "BROWSER": None})
        if wanted("loopback"):
            stays("a link to this computer (http://localhost:8123/...) -> the host", "http://localhost:8123/cb?code=" + SECRET)
            stays("a link to this computer through gio -> the host, in the made-up browser", "http://127.0.0.1:8124/cb?code=" + SECRET,
                  ["gio", "open", "http://127.0.0.1:8124/cb?code=" + SECRET], env={"PATH": no_links_bin, "BROWSER": None})
        if wanted("way back"):
            stays("a sign-in whose redirect_uri is http://localhost:PORT/x -> the host",
                  "https://login.example.com/auth?code=%s&redirect_uri=http%%3A%%2F%%2Flocalhost%%3A8123%%2Fx" % SECRET)
            stays("a sign-in whose redirect_uri is someapp://x -> the host",
                  "https://login.example.com/auth?code=%s&redirect_uri=someapp://x" % SECRET)
        if wanted("long"):
            stays("a link over 2048 bytes -> the host", url("long", "&pad=" + "a" * 2100))
        if wanted("not a link"):
            stays("mailto: -> the host's own opener, as it was asked", "mailto:someone@example.com", browser=False)
            path = os.path.join(rig.work, "a file of mine.txt")
            write(path, "hello\n")
            stays("a file -> the host's own opener, as it was asked", path, browser=False)
        if wanted("keeper"):
            mark = rig.log_size(rig.host_log)
            records = stays("an entry with SPATIAND_LINKS=here -> the host", url("keeper"), app="keeper")
            check("... without the opener at all", records and records[0]["turn"] is None
                  and url("keeper") not in open(rig.host_log).read()[mark:] and "keeper opens a link" not in open(rig.host_log).read()[mark:], records)
        if wanted("loop guard"):
            stays("come back from the host's opener once (a turn set) -> handed on, the host not asked", url("turned"),
                  env={"SPATIAND_LINKS_TURN": "1"})
            check("... and the turn counted", [r["turn"] for r in rig.with_url("host", url("turned"))] == ["2"], rig.with_url("host", url("turned")))
            done_ = rig.run("linker", "turned-out", ["xdg-open", url("turned-out")], env={"SPATIAND_LINKS_TURN": "3"})
            settle(1)
            check("come back three times -> given up, exit 4, nothing opened anywhere",
                  done_["rc"] == 4 and not rig.with_url("host", url("turned-out")) and not rig.with_url("device", url("turned-out")), done_)
        if wanted("twenty"):
            time.sleep(11)  # what went before is out of the count
            links = [url("burst-%02d" % n) for n in range(20)]
            script = " ".join("xdg-open '%s' &" % l for l in links) + " wait"
            done_ = rig.run("linker", "twenty", ["sh", "-c", script], timeout=60)
            settle(5)
            device = {l: len(rig.with_url("device", l)) for l in links}
            host = {l: len(rig.with_url("host", l)) for l in links}
            browsed = {l: len(rig.with_url("browser", l)) for l in links}
            went = sum(device.values())
            each_once = all(device[l] + host[l] == 1 for l in links)
            no_loop = all(r["turn"] == "1" for l in links for r in rig.with_url("host", l))
            check("twenty links at once -> five to the device, fifteen kept, none lost, none twice, no loop",
                  done_["rc"] == 0 and went == 5 and each_once and no_loop and all(browsed[l] == host[l] for l in links),
                  {"device": went, "host": sum(host.values()), "browser": sum(browsed.values()), "done": done_})
        if wanted("held up"):
            time.sleep(11)
            os.kill(rig.host.pid, signal.SIGSTOP)
            link = url("held-up")
            began = time.time()
            done_ = rig.run("linker", "held-up", ["xdg-open", link])
            took = time.time() - began
            os.kill(rig.host.pid, signal.SIGCONT)
            settle(3)
            check("the opener asked of a host that does not answer -> the host's own opener within its patience, and not sent later",
                  done_["rc"] == 0 and took < 4 and len(rig.with_url("host", link)) == 1 and not rig.with_url("device", link),
                  {"took": round(took, 2), "done": done_, "device": rig.with_url("device", link)})
        room_log = rig.rooms["opens"][1]
        check("the room's log says it opened them, naming their host only (the card is not read here)",
              "a link to example.com from an application there, opened in SpatiMesh" in open(room_log, errors="replace").read(), room_log)
        rig.stop(room)

        if wanted("host gone"):
            rig.stop(rig.host)
            link = url("host-gone")
            done_ = rig.run("linker", "host-gone", ["xdg-open", link])
            settle()
            check("the opener asked with the host stopped -> the host's own opener, at once",
                  done_["rc"] == 0 and done_["seconds"] < 2.5 and len(rig.with_url("host", link)) == 1, done_)

        logs = [rig.host_log] + [log for _, log in rig.rooms.values()]
        check("no log carries a link whole", not any(SECRET in open(l, errors="replace").read() for l in logs),
              [l for l in logs if SECRET in open(l, errors="replace").read()])
    finally:
        for p in rig.procs:
            try:
                os.kill(p.pid, signal.SIGCONT)
            except OSError:
                pass
            rig.stop(p, wait=5)
        # The applications the host started, in groups of their own: everything left in this
        # sandbox's process numbers but this script goes with it, as the sandbox does.
    bad = [n for n, ok in results if not ok]
    print("\n%d of %d passed" % (len(results) - len(bad), len(results)))
    for b in bad:
        print("  failed:", b)
    return 1 if bad else 0


if __name__ == "__main__":
    args = sys.argv[1:]
    if args and args[0] == "--inside":
        work, folder = args[1], args[2]
        only = args[4].split(",") if len(args) > 4 and args[3] == "--only" else []
        sys.exit(inside(work, folder, only))
    if not args:
        sys.exit(__doc__)
    args[0] = os.path.abspath(args[0])
    sys.exit(sealed(args))
