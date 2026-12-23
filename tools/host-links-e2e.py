#!/usr/bin/env python3
"""A link an application on a host opens, end to end: to the device, its sign-in's way back, the
row that opens it on the host instead -- or kept on the host.

    tools/host-links-e2e.py <folder of the debug programs> [--only name,name] [--keep]

The folder holds spatiand-host, spatiand-host-open, spatiand (the room) and
examples/probe-session (cargo build -p spatiand-host -p ... -- one cargo go each: see
tools/check-own-wayland.sh), all against Spatiand's FFmpeg as CI builds them (tools/ci-deps.sh), and
this run with the LD_LIBRARY_PATH CI uses.

**Two machines in one**, each sealed off from this one's own (bwrap: its own /tmp, runtime folder,
process numbers and network; the homes in a folder on disk, tools/scratch_dir.py), so it is safe
beside the owner's host and room:

    the host side    spatiand-host on a port of its own, a made-up catalogue, a made-up default
                     browser (an entry in a data folder and the home's mimeapps.list) and a
                     recording xdg-open later on PATH that hands an address of the web on to the
                     system's own xdg-open -- which opens the made-up browser, so "kept on the host"
                     is seen, not assumed. Five applications it starts, "linker", "keeper"
                     (SPATIAND_LINKS=here), "plain" (a home where nobody chose a default browser), "own"
                     (a home where another one was chosen, after one that is there no more) and
                     "launched", whose launcher ends as it starts,
                     run the commands they are given: xdg-open, Python's
                     webbrowser and gio are real programs opening links inside an application the
                     host started; a sign-in's made-up listener, and a window of the first two
                     (tools/window-menu-e2e.py's client), are theirs too.
    the device side  the headless room (SPATIAND_BACKEND=headless) and the snapshot room, whose
                     steps open a window's menu and press its rows as tools/window-menu-e2e.py
                     drives it, both SPATIAND_HMD=null SPATIAND_INPUT=off, attached as the session
                     -- SpatiMesh a stand-in that writes down what it was started with, which is
                     what arrived on the device -- and one with no SpatiMesh; the first also with its
                     loop held still, as that of a room with no display to show itself on is, while its
                     sessions go on, also while the host is stopped or killed and started again; and
                     probe-session, a
                     session that never says it opens links, or says so and no more, as a device
                     built before it could say which links it has.

(And tools/install-host-here.sh, which restarts a running host only if nothing is open in it: the
whole script against this host and against made-up answers, with a build, an installer and a
systemctl that do nothing but write down what they were asked.)

Each side has a loopback of its own, which a sign-in's way back needs: the device listens on its
own `localhost:PORT` while the application listens on the host's. The two are joined by a relay of
the session's UDP over a Unix socket in a runtime folder of the run's own. (A veth pair between two
network namespaces would be the plainer join; on a system that keeps unprivileged user namespaces
from having capabilities -- Ubuntu's kernel.apparmor_restrict_unprivileged_userns -- nothing here
may make one.) The device side is driven over a socket of its own, by the host side.

Each case is pass or fail; it exits 0 only if every case passed. Its records and logs are kept in
the folder it says if anything failed (or with --keep).
"""
import ctypes, json, os, secrets, selectors, shutil, signal, socket, struct, subprocess, sys, tempfile, threading, time

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
from scratch_dir import done, scratch  # noqa: E402  (a rig's files go on disk, not in /tmp's memory)

PORT = 48410          # the host's session port (and the one after it, its side link)
SIGN_IN = 48731       # a made-up application's sign-in listener, on the host's loopback
IN_USE = 48732        # a port the device has in use already
SILENT = 48733        # one that may be listened at there and says nothing when it is asked (LED)
FULL = 48734          # where that one leads
SECRET = "SECRET4242"  # in every link: no log may carry it
KEEP_PICTURE = "/home/paulus/data/spatiand/host-links-menu.png"


def bwrap(run, work):
    uid = os.getuid()
    return ["bwrap", "--dev-bind", "/", "/", "--tmpfs", "/tmp", "--tmpfs", "/run/user/%d" % uid,
            "--bind", run, run, "--proc", "/proc", "--bind", work, work,
            # No gamepad of the sealed host's in the machine's own list of devices.
            "--ro-bind", "/dev/null", "/dev/uinput",
            "--unshare-net", "--unshare-ipc", "--unshare-pid", "--die-with-parent"]


def sealed(argv):
    """Run this script again in two sandboxes: the device side, and the host side, which drives it."""
    keep = "--keep" in argv
    argv = [a for a in argv if a != "--keep"]
    # What is running already, for the record: nothing of it is touched, and nothing here can reach
    # it (their own networks, process numbers and runtime folders).
    print("already running here:", subprocess.run(["pgrep", "-a", "spatiand"], capture_output=True, text=True).stdout.strip() or "nothing")
    work = tempfile.mkdtemp(prefix="hle-", dir=scratch("host-links-e2e"))
    # Sockets: the device side's, and the relay's two ends. In memory, and small.
    run = os.path.join("/run/user/%d" % os.getuid(), "hle-" + secrets.token_hex(4))
    os.makedirs(run, mode=0o700)
    device = subprocess.Popen(bwrap(run, work) + [sys.executable, "-I", os.path.abspath(__file__), "--device", work, run],
                              stdout=open(os.path.join(work, "device-agent.log"), "w"), stderr=subprocess.STDOUT)
    try:
        for _ in range(100):
            if os.path.exists(os.path.join(run, "device.sock")):
                break
            time.sleep(0.1)
        code = subprocess.call(bwrap(run, work) + [sys.executable, "-I", os.path.abspath(__file__), "--inside", work, run] + argv)
    finally:
        device.terminate()
        try:
            device.wait(timeout=10)
        except subprocess.TimeoutExpired:
            device.kill()
            device.wait()
        shutil.rmtree(run, ignore_errors=True)
    if code == 0 and not keep:
        done(work)
    else:
        print("kept for a look:", work)
    return code


def at_rest(work):
    """Wait until the folder the homes and the records are in answers promptly. On a share that is
    writing out what a build has just left on it, an open or a rename takes seconds, and a room, a
    browser or an opener stands still in it for as long."""
    until, name = time.time() + 120, os.path.join(work, "at-rest")
    while time.time() < until:
        began = time.time()
        for _ in range(3):
            write(name + ".new", "x" * 4096)
            os.rename(name + ".new", name)
        if time.time() - began < 1:
            return
    raise SystemExit("three small files still take over a second in %s: nothing can be timed there" % work)


def write(path, text, mode=None):
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "w") as f:
        f.write(text)
    if mode:
        os.chmod(path, mode)


class Relay:
    """One end of the join between the two sides' networks: the session's UDP, each datagram on a
    Unix socket with its flow and port before it. The device's end listens at the host's ports on
    its loopback; the host's end sends each flow on from a socket of its own to the same port on its
    loopback, and what comes back goes back the same way."""

    def __init__(self, run, side, ports=()):
        self.side = side
        self.unix = socket.socket(socket.AF_UNIX, socket.SOCK_DGRAM)
        self.unix.bind(os.path.join(run, "relay-%s.sock" % side))
        self.peer = os.path.join(run, "relay-%s.sock" % ("b" if side == "a" else "a"))
        self.select = selectors.DefaultSelector()
        self.select.register(self.unix, selectors.EVENT_READ, ("unix", None))
        self.flows = {}
        self.known = {}
        for port in ports:
            listener = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
            listener.bind(("127.0.0.1", port))
            self.select.register(listener, selectors.EVENT_READ, ("listen", port))
        threading.Thread(target=self.loop, daemon=True).start()

    def send(self, flow, port, data):
        try:
            self.unix.sendto(struct.pack("!IH", flow, port) + data, self.peer)
        except OSError:
            pass  # the other end not there yet: QUIC sends again

    def loop(self):
        while True:
            for key, _ in self.select.select():
                kind, what = key.data
                try:
                    if kind == "unix":
                        data = self.unix.recv(1 << 17)
                        flow, port = struct.unpack("!IH", data[:6])
                        if self.side == "a":
                            if flow not in self.flows:
                                out = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
                                out.connect(("127.0.0.1", port))
                                self.flows[flow] = (out, port)
                                self.select.register(out, selectors.EVENT_READ, ("flow", flow))
                            self.flows[flow][0].send(data[6:])
                        elif flow in self.flows:
                            listener, _, address = self.flows[flow]
                            listener.sendto(data[6:], address)
                    elif kind == "listen":
                        data, address = key.fileobj.recvfrom(1 << 17)
                        flow = self.known.get((what, address))
                        if flow is None:
                            flow = len(self.known) + 1
                            self.known[(what, address)] = flow
                            self.flows[flow] = (key.fileobj, what, address)
                        self.send(flow, what, data)
                    else:
                        # Not waited for: what it was woken for may be that nobody listens there now
                        # (a host that has ended), which a send of this same turn has been told.
                        self.send(what, self.flows[what][1], key.fileobj.recv(1 << 17, socket.MSG_DONTWAIT))
                except OSError:
                    pass


def stands_still(pid, still):
    """Hold the first thread of `pid` still where it waits for its next turn, or let it go on: a
    room's loop, with its sessions, which are threads of their own, going on all the while."""
    SEIZE, INTERRUPT, DETACH, ANY_THREAD = 0x4206, 0x4207, 17, 0x40000000
    libc = ctypes.CDLL(None, use_errno=True)
    libc.ptrace.argtypes = [ctypes.c_long] * 4

    def trace(request):
        if libc.ptrace(request, pid, 0, 0) != 0:
            raise OSError(ctypes.get_errno(), "ptrace: " + os.strerror(ctypes.get_errno()))

    if not still:
        return trace(DETACH)
    for _ in range(500):
        trace(SEIZE)
        trace(INTERRUPT)
        os.waitpid(pid, ANY_THREAD)
        # epoll_wait or one of its kin (x86-64, arm64): nothing is held there that a session wants.
        if open("/proc/%d/syscall" % pid).read().split()[0] in ("232", "281", "441", "22"):
            return
        trace(DETACH)
        time.sleep(0.003)
    raise RuntimeError("its loop never waits")


def device_agent(work, run):
    """The device side: the relay's end, and whatever the host side asks of it over a socket."""
    Relay(run, "b", ports=(PORT, PORT + 1))
    os.makedirs("/tmp/.X11-unix", mode=0o1777)
    os.chmod("/tmp/.X11-unix", 0o1777)
    procs, held = {}, {}
    server = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    server.bind(os.path.join(run, "device.sock"))
    server.listen(4)
    while True:
        conn, _ = server.accept()
        stream = conn.makefile("rw")
        for line in stream:
            asked = json.loads(line)
            op, out = asked["op"], {}
            try:
                if op == "spawn":
                    for folder in asked.get("mkdirs", []):
                        os.makedirs(folder, mode=0o700, exist_ok=True)
                    procs[asked["name"]] = subprocess.Popen(asked["argv"], env=asked["env"], stdout=open(asked["log"], "a"), stderr=subprocess.STDOUT)
                    out = {"pid": procs[asked["name"]].pid}
                elif op == "signal":
                    proc = procs.get(asked["name"])
                    if proc and proc.poll() is None:
                        proc.send_signal(asked["sig"])
                elif op == "wait":
                    try:
                        out = {"rc": procs[asked["name"]].wait(timeout=asked["timeout"])}
                    except subprocess.TimeoutExpired:
                        out = {"rc": None}
                elif op == "still":
                    stands_still(procs[asked["name"]].pid, asked["still"])
                elif op == "alive":
                    out = {"alive": procs[asked["name"]].poll() is None}
                elif op == "run":
                    env = {k: v for k, v in os.environ.items() if "proxy" not in k.lower()}
                    r = subprocess.run(asked["argv"], env=env, capture_output=True, text=True, timeout=asked.get("timeout", 30))
                    out = {"rc": r.returncode, "stdout": r.stdout, "stderr": r.stderr[-1500:]}
                elif op == "hold":
                    held[asked["port"]] = socket.create_server(("127.0.0.1", asked["port"]))
                elif op == "fill":
                    held[asked["port"]] = full = [socket.create_server(("127.0.0.1", asked["port"]), backlog=1)]
                    for _ in range(100):
                        full.append(socket.socket())
                        full[-1].settimeout(0.3)
                        try:
                            full[-1].connect(("127.0.0.1", asked["port"]))
                        except TimeoutError:
                            break
                elif op == "tell":
                    # What a room is told over its control socket, and what it says to that.
                    room = socket.socket(socket.AF_UNIX)
                    room.settimeout(8)
                    room.connect(asked["control"])
                    room.sendall(asked["line"].encode() + b"\n")
                    said = []
                    while not said or said[-1].startswith("window "):
                        said += [line for line in room.recv(1 << 16).decode().splitlines()]
                    room.close()
                    out = {"said": said}
                elif op == "release":
                    held.pop(asked["port"]).close()
                elif op == "open":
                    probe = socket.socket()
                    probe.settimeout(3)
                    out = {"open": probe.connect_ex(("127.0.0.1", asked["port"])) == 0}
                    probe.close()
                elif op == "quit":
                    for proc in procs.values():
                        if proc.poll() is None:
                            proc.terminate()
                    stream.write("{}\n")
                    stream.flush()
                    return 0
            except Exception as e:  # said back, for the host side to show
                out = {"error": repr(e)}
            stream.write(json.dumps(out) + "\n")
            stream.flush()


class Device:
    """The device side, as the host side drives it."""

    def __init__(self, run):
        self.sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        self.sock.connect(os.path.join(run, "device.sock"))
        self.stream = self.sock.makefile("rw")

    def ask(self, **asked):
        self.stream.write(json.dumps(asked) + "\n")
        self.stream.flush()
        answer = json.loads(self.stream.readline())
        if "error" in answer:
            raise SystemExit("the device side: %s" % answer["error"])
        return answer


# The application the host starts: it writes down its environment, then runs each command it is
# given (one JSON object a line, on a pipe of its own) with that environment, as an application's
# own call of xdg-open would be, and writes down how it ended; or starts it and goes on.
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
            if asked.get("background"):
                subprocess.Popen(asked["argv"], env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
                r = subprocess.CompletedProcess(asked["argv"], 0, "", "")
            else:
                r = subprocess.run(asked["argv"], env=env, capture_output=True, text=True, timeout=60)
            with open(os.path.join(here, "done-%s.json" % asked["case"]), "w") as out:
                json.dump({"rc": r.returncode, "seconds": time.time() - began, "stderr": r.stderr[-2000:]}, out)
'''

# A made-up application's sign-in, listening on the host's loopback as a desktop application's
# does: each request written down, and answered.
SIGN_IN_SERVER = r'''
import http.server, json, os, sys, time
port, records = int(sys.argv[1]), sys.argv[2]
class Answer(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        name = os.path.join(records, "signin-%d-%d.json" % (os.getpid(), time.time_ns()))
        with open(name + ".new", "w") as f:
            json.dump({"path": self.path}, f)
        os.rename(name + ".new", name)
        body = ("signed in: %s" % self.path).encode()
        self.send_response(200)
        self.send_header("Content-Type", "text/plain")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)
    def log_message(self, *args):
        pass
http.server.HTTPServer(("127.0.0.1", port), Answer).serve_forever()
'''

# What a Mac can have, and this system cannot: a port that a room may listen at beside a program that is
# there at all addresses, which has as many waiting as it lets wait and leaves one more without an answer.
# Linux lets nobody listen beside a listener. **So this is a workaround**: a library loaded into the rooms
# (LD_PRELOAD) leads their own connections to that port to another one, whose listener is full.
#
# The proper way leaves the rooms as they are: a rule in the device side's own network that drops what goes
# to that port,
#     nft add table inet rig
#     nft add chain inet rig in '{ type filter hook input priority 0; }'
#     nft add rule inet rig in tcp dport 48733 drop
# with CAP_NET_ADMIN in its sandbox (bwrap --cap-add). It was refused here on 2026-12-24 (Ubuntu, bubblewrap
# 0.11.1): the first of these says "Could not process rule: Operation not permitted". The sandbox has the
# capability, but AppArmor lets nothing that bubblewrap starts use one, not even in a network of its own
# (/etc/apparmor.d/bwrap-userns-restrict, `profile unpriv_bwrap`: `audit deny capability`), which the kernel's
# log says as well: profile="unpriv_bwrap" comm="nft" capname="net_admin".
LED = r'''
#define _GNU_SOURCE
#include <dlfcn.h>
#include <netinet/in.h>
int connect(int fd, const struct sockaddr *to, socklen_t size) {
    int (*real)(int, const struct sockaddr *, socklen_t) = dlsym(RTLD_NEXT, "connect");
    struct sockaddr_in other;
    if (to->sa_family == AF_INET && ((const struct sockaddr_in *)to)->sin_port == htons(%d)) {
        other = *(const struct sockaddr_in *)to;
        other.sin_port = htons(%d);
        to = (const struct sockaddr *)&other;
    }
    return real(fd, to, size);
}
'''

# A program that writes down how it was started: one file a call, as several run at once.
RECORDER = r'''#!/usr/bin/env python3
import json, os, sys, time
kind, folder = %r, %r
record = {"argv": sys.argv[1:], "turn": os.environ.get("SPATIAND_LINKS_TURN"), "browser": os.environ.get("BROWSER"),
          "path": os.environ.get("PATH"), "data_dirs": os.environ.get("XDG_DATA_DIRS"),
          "socket": os.environ.get("SPATIAND_LINKS_SOCKET"), "links": os.environ.get("SPATIAND_LINKS"),
          "app": os.environ.get("SPATIAND_REMOTE_APP"), "pid": os.getpid(), "at": time.time(), "in": os.getcwd()}
name = os.path.join(folder, "%%s-%%d-%%d.json" %% (kind, os.getpid(), time.time_ns()))
with open(name + ".new", "w") as f:
    json.dump(record, f)
os.rename(name + ".new", name)
%s
'''


class Rig:
    def __init__(self, work, run, programs):
        self.work = work
        self.programs = programs
        self.uid = os.getuid()
        self.records = os.path.join(work, "records")
        os.makedirs(self.records)
        os.makedirs("/tmp/.X11-unix", mode=0o1777)
        os.chmod("/tmp/.X11-unix", 0o1777)
        self.procs = []
        self.cases = 0
        self.device = Device(run)
        self.relay = Relay(run, "a")
        self.made_up_browser = os.path.join(work, "bin", "madeup-browser")
        # It ends at once, as a second start of a browser does, but for one address it stays open.
        write(self.made_up_browser, RECORDER % ("browser", self.records,
              'if any("stays-open" in arg for arg in sys.argv[1:]):\n    time.sleep(30)\n'), 0o755)
        # The host's own opener: after writing down, an address of the web goes on to the system's
        # xdg-open, which opens the made-up browser; anything else stops here, and one it is to fail at.
        # The desktop it would look for is named (DE), being none: it asks a session bus for it, which is
        # not there, dbus-launch starts one, and of two at once the second stands still for three seconds.
        self.real_bin = os.path.join(work, "realbin")
        write(os.path.join(self.real_bin, "xdg-open"), RECORDER % ("host", self.records,
              'if any("opener-fails" in arg for arg in sys.argv[1:]):\n    sys.exit(4)\n'
              'if sys.argv[1:] and sys.argv[1].startswith(("http://", "https://")):\n'
              '    os.execve("/usr/bin/xdg-open", ["xdg-open"] + sys.argv[1:], dict(os.environ, DE="generic"))\n'
              'if any("stays-open" in arg for arg in sys.argv[1:]):\n    time.sleep(30)\n'), 0o755)
        self.mesh = os.path.join(work, "mesh")
        write(os.path.join(self.mesh, "run.sh"), RECORDER % ("device", self.records, ""), 0o755)
        write(os.path.join(work, "signin.py"), SIGN_IN_SERVER)
        write(os.path.join(work, "led.c"), LED % (SILENT, FULL))
        self.led = os.path.join(work, "led.so")
        subprocess.run(["cc", "-shared", "-fPIC", "-o", self.led, os.path.join(work, "led.c"), "-ldl"], check=True)
        self.device.ask(op="fill", port=FULL)

        # The host's home.
        self.host_home = os.path.join(work, "host-home")
        self.sysdata = os.path.join(work, "sysdata")
        # Another, whose program is only to be found from the folder its entry says it starts in.
        self.other_browser = os.path.join(work, "other browser")
        os.makedirs(self.other_browser)
        os.symlink(self.made_up_browser, os.path.join(self.other_browser, "other-browser"))
        write(os.path.join(self.sysdata, "applications", "madeup-browser.desktop"),
              "[Desktop Entry]\nType=Application\nName=Made-up Browser\nExec=%s %%u\n"
              "MimeType=x-scheme-handler/http;x-scheme-handler/https;text/html;\n" % self.made_up_browser)
        write(os.path.join(self.sysdata, "applications", "other-browser.desktop"),
              "[Desktop Entry]\nType=Application\nName=Other Browser\nPath=%s\nExec=other-browser %%u\n"
              "MimeType=x-scheme-handler/http;x-scheme-handler/https;\n" % self.other_browser)
        write(os.path.join(self.sysdata, "applications", "gone-browser.desktop"),
              "[Desktop Entry]\nType=Application\nName=Gone Browser\nExec=/opt/gone-browser/run %u\nMimeType=x-scheme-handler/http;x-scheme-handler/https;\n")
        write(os.path.join(work, "own-config", "mimeapps.list"),
              "[Default Applications]\n" + "".join("%s=gone-browser.desktop;other-browser.desktop\n" % of
                                                   for of in ("x-scheme-handler/http", "x-scheme-handler/https", "text/html")))
        write(os.path.join(self.sysdata, "applications", "mimeinfo.cache"),
              "[MIME Cache]\ntext/html=madeup-browser.desktop;\nx-scheme-handler/http=madeup-browser.desktop;\n"
              "x-scheme-handler/https=madeup-browser.desktop;\n")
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
        for app, extra in (("linker", ""), ("keeper", 'env = [["SPATIAND_LINKS", "here"]]\n'),
                           ("plain", 'env = [["XDG_CONFIG_HOME", "%s"]]\n' % os.path.join(work, "plain-config")),
                           ("own", 'env = [["XDG_CONFIG_HOME", "%s"]]\n' % os.path.join(work, "own-config"))):
            apps.append('[[app]]\nid = "%s"\nname = "%s"\nexec = "%s"\nargs = ["-I", "%s", "%s"]\n%s' % (
                app, app.title(), sys.executable, os.path.join(work, "app.py"), os.path.join(work, app), extra))
        apps.append('[[app]]\nid = "launched"\nname = "Launched"\nexec = "/bin/sh"\nargs = ["-c", "%s -I %s %s &"]\n' % (
            sys.executable, os.path.join(work, "app.py"), os.path.join(work, "launched")))
        write(os.path.join(self.host_home, ".config", "spatiand-host", "apps.toml"), "\n".join(apps))
        write(os.path.join(work, "app.py"), APP)
        self.host_log = os.path.join(work, "host.log")
        open(self.host_log, "w").close()
        self.control = "/run/user/%d/spatiand-host/control" % self.uid
        self.host = None
        self.rooms = {}
        # Every device's certificate, trusted before the host starts: it reads its list again only
        # once a second, and a device that came sooner would be refused.
        for name in ("keeps", "opens", "menu"):
            home = os.path.join(work, "room-" + name)
            self.identity("room-" + name, os.path.join(home, ".config", "spatiand"))
            write(os.path.join(home, ".config", "spatiand", "prefs.toml"),
                  '[[remote]]\nhost = "127.0.0.1:%d"\nfingerprint = "%s"\n' % (PORT, self.host_fp))
        self.identity("probe", os.path.join(work, "probe-tmp", "spatiand-probe-session"))

    def base_env(self, home, runtime, make=True):
        env = {k: v for k, v in os.environ.items() if k not in (
            "DISPLAY", "WAYLAND_DISPLAY", "BROWSER", "XDG_CURRENT_DESKTOP", "XDG_SESSION_DESKTOP", "DESKTOP_SESSION",
            "KDE_FULL_SESSION", "GNOME_DESKTOP_SESSION_ID", "DBUS_SESSION_BUS_ADDRESS", "XDG_DATA_DIRS", "XDG_CONFIG_DIRS",
            "SPATIAND_ASSIST_KEY", "SPATIAND_CHROMIUM", "SPATIAND_LINKS", "SPATIAND_WINDOW") and not k.startswith("SPATIAND_LINKS_")
            and "proxy" not in k.lower()}
        if make:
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
        mark = self.log_size(self.host_log)
        self.host = subprocess.Popen([self.programs["spatiand-host"], "--port", str(PORT)], env=self.host_env,
                                     stdout=open(self.host_log, "a"), stderr=subprocess.STDOUT)
        self.procs.append(self.host)
        self.wait_log(self.host_log, "links: what the applications here open goes to", 40, "the host to be ready", mark)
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
            while True:
                part = s.recv(1 << 16)
                if not part:
                    break
                got += part
                last = got.rstrip(b"\n").split(b"\n")[-1]
                if got.endswith(b"\n") and not last.startswith((b"window ", b"program ")):
                    break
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

    def launch_again(self, *apps):
        """The applications of a host that has gone, started by the one that runs now."""
        for app in apps:
            here = os.path.join(self.work, app)
            for pid in filter(str.isdigit, os.listdir("/proc")):
                try:
                    if here.encode() in open("/proc/%s/cmdline" % pid, "rb").read().split(b"\0"):
                        os.kill(int(pid), signal.SIGKILL)
                except OSError:
                    pass
            os.remove(os.path.join(here, "ready"))
            self.launch(app)

    def app_env(self, app):
        return json.load(open(os.path.join(self.work, app, "env.json")))

    def run(self, app, case, argv, env=None, timeout=40, background=False):
        """Have `app` run `argv` and wait for it to end (or only start, `background`): how it ended."""
        self.cases += 1
        case = "%03d" % self.cases  # a file's name, whatever the case is called
        with open(os.path.join(self.work, app, "in"), "w") as f:
            f.write(json.dumps({"case": case, "argv": argv, "env": env or {}, "background": background}) + "\n")
        answer = os.path.join(self.work, app, "done-%s.json" % case)
        until = time.time() + timeout
        while time.time() < until:
            if os.path.exists(answer):
                time.sleep(0.05)
                return json.load(open(answer))
            time.sleep(0.05)
        return {"rc": None, "seconds": timeout, "stderr": "did not end"}

    # -- the device side
    def room_env(self, name, spatimesh, more=None):
        home = os.path.join(self.work, "room-" + name)
        runtime = "/run/user/%d/room-%s" % (self.uid, name)
        env = self.base_env(home, runtime, make=False)
        env.update({"SPATIAND_HMD": "null", "SPATIAND_INPUT": "off", "SPATIAND_MEDIA_MUTE": "1"})
        if spatimesh:
            env["SPATIAND_CHROMIUM"] = self.mesh
        env.update(more or {})
        return env, runtime

    def start_room(self, name, spatimesh, more=None):
        env, runtime = self.room_env(name, spatimesh, dict({"SPATIAND_BACKEND": "headless", "LD_PRELOAD": self.led}, **(more or {})))
        log = os.path.join(self.work, "room-%s.log" % name)
        self.device.ask(op="spawn", name=name, argv=[self.programs["spatiand"]], env=env, log=log, mkdirs=[runtime])
        self.rooms[name] = log
        return name

    def tell(self, name, line):
        return self.device.ask(op="tell", control="/run/user/%d/room-%s/spatiand/control" % (self.uid, name), line=line)["said"]

    def stop_room(self, name, wait=10):
        self.device.ask(op="signal", name=name, sig=signal.SIGTERM)
        if self.device.ask(op="wait", name=name, timeout=wait)["rc"] is None:
            self.device.ask(op="signal", name=name, sig=signal.SIGKILL)
            self.device.ask(op="wait", name=name, timeout=5)

    def stop(self, proc, wait=10):
        if proc.poll() is None:
            proc.terminate()
            try:
                proc.wait(timeout=wait)
            except subprocess.TimeoutExpired:
                proc.kill()
                proc.wait()

    def start_probe(self, *more):
        tmp = os.path.join(self.work, "probe-tmp")
        env = self.base_env(os.path.join(self.work, "probe-home"), "/run/user/%d/probe" % self.uid, make=False)
        env["TMPDIR"] = tmp
        self.device.ask(op="spawn", name="probe", argv=[self.programs["probe-session"], "127.0.0.1:%d" % PORT, self.host_fp, "--seconds", "60", *more],
                        env=env, log=os.path.join(self.work, "probe.log"), mkdirs=[env["XDG_RUNTIME_DIR"]])
        return "probe"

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
        """What each recorder was started with, in no order."""
        out = []
        for name in sorted(os.listdir(self.records)):
            if name.startswith(kind + "-") and name.endswith(".json"):
                out.append(json.load(open(os.path.join(self.records, name))))
        return out

    def with_url(self, kind, url):
        return [r for r in self.seen(kind) if url in r["argv"]]


def inside(work, folder, run, only):
    programs = {name: os.path.join(folder, name) for name in ("spatiand-host", "spatiand-host-open", "spatiand")}
    programs["probe-session"] = os.path.join(folder, "examples", "probe-session")
    for name, path in programs.items():
        if not os.access(path, os.X_OK):
            raise SystemExit("no %s at %s" % (name, path))
    at_rest(work)
    rig = Rig(work, run, programs)
    results = []
    opener = os.path.realpath(programs["spatiand-host-open"])
    # The opener as the host names it: beside its own program, as that really is.
    named = os.path.join(os.path.dirname(os.path.realpath(programs["spatiand-host"])), "spatiand-host-open")
    window_client = [sys.executable, "-I", os.path.join(HERE, "window-menu-e2e.py"), "--client"]

    def check(name, ok, detail=""):
        results.append((name, bool(ok)))
        print(("ok    " if ok else "FAIL  ") + name + ("" if ok or not detail else "   " + str(detail)[:900]), flush=True)

    def wanted(name):
        return not only or any(o in name for o in only)

    def url(case, extra=""):
        return "https://example.com/%s?code=%s%s" % (case, SECRET, extra)

    def settle(seconds=2.5):
        # For the room to take what the host sent and start SpatiMesh, and for a browser to start.
        at_rest(work)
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

    def crosses(name, link, argv=None, env=None, app="linker"):
        done_ = rig.run(app, name, argv or ["xdg-open", link], env=env)
        settle()
        device = rig.with_url("device", link)
        host = rig.with_url("host", link)
        browsed = rig.with_url("browser", link)
        check(name, done_["rc"] == 0 and len(device) == 1 and not host and not browsed,
              {"done": done_, "device": device, "host": host, "browser": browsed})

    # Where a link was opened: on the host, by its opener and in its browser; or on the device.
    on_the_host, on_the_device = {"host": 1, "browser": 1, "device": 0}, {"host": 0, "browser": 0, "device": 1}
    in_no_place = dict.fromkeys(on_the_host, 0)

    def silent_sign_in(case):
        return "https://login.example.com/authorize?code=%s&case=%s&redirect_uri=http://localhost:%d/cb" % (SECRET, case, SILENT)

    def places(link):
        return {kind: len(rig.with_url(kind, link)) for kind in on_the_host}

    def rows_said(log):
        """Each `roomrow:` step's list of the menu's rows, with the window the menu is of, in order."""
        said, of = [], None
        for line in open(log, errors="replace").read().splitlines():
            if "window: the menu of Some(" in line:
                of = line.split("window: the menu of Some(", 1)[1].split(")", 1)[0].strip('"')
            if "its rows are [" in line:
                said.append((of, json.loads(line.split("its rows are ", 1)[1])))
        return said

    # tools/install-host-here.sh, all of it, with what it calls made up: a build that leaves a release
    # whose installer does nothing, a git that names a commit, and a systemctl that only writes down
    # what it was asked. It ends where it looks for the FFmpeg of the host that was not installed.
    made = os.path.join(work, "install")

    def install_script(runtime):
        """Whether it restarted the host whose runtime folder this is, and what it said."""
        for name, text in (("bin/systemctl", 'echo "$@" >> "%s/asked"' % made),
                           ("bin/git", '[ "$3" != rev-parse ] || echo 00000000'),
                           ("tools/make-host-release.sh", 'mkdir -p "$SPATIAND_DIST/spatiand-$SPATIAND_VERSION-host-linux-$(uname -m)"\n'
                            'ln -sf /bin/true "$SPATIAND_DIST/spatiand-$SPATIAND_VERSION-host-linux-$(uname -m)/install.sh"')):
            write(os.path.join(made, name), "#!/bin/sh\n" + text + "\n", 0o755)
        for name in ("install-host-here.sh", "host-in-use.py"):
            if not os.path.islink(os.path.join(made, "tools", name)):
                os.symlink(os.path.join(HERE, name), os.path.join(made, "tools", name))
        write(os.path.join(made, "asked"), "")
        ran = subprocess.run(["bash", os.path.join(made, "tools", "install-host-here.sh")], capture_output=True, text=True, timeout=60,
                             env={"PATH": made + "/bin:/usr/bin:/bin", "HOME": made, "XDG_DATA_HOME": made, "XDG_RUNTIME_DIR": runtime,
                                  "SPATIAND_FFMPEG": made, "SPATIAND_TARGET": made, "SPATIAND_DIST": made, "SPATIAND_VERSION": "rig"})
        asked = open(os.path.join(made, "asked")).read().splitlines()
        assert "--user is-active --quiet spatiand-host" in asked, ran.stdout + ran.stderr
        return {"restarted": "--user restart spatiand-host" in asked, "said": ran.stdout + ran.stderr}

    room = None
    try:
        rig.start_host()
        if wanted("install"):
            got = install_script(rig.host_env["XDG_RUNTIME_DIR"])
            check("the install script, of a host that has started nothing -> restarted", got["restarted"], got)
        rig.launch("linker")
        rig.launch("keeper")
        rig.launch("plain")
        rig.launch("launched")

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
              ("Exec=%s --else %s %%u\n" % (named, rig.made_up_browser)) in text and "Name=Made-up Browser\n" in text, text)
        kept = rig.app_env("keeper")
        check("an entry with SPATIAND_LINKS=here is handed none of it",
              not kept.get("PATH", "").startswith(bin_) and kept.get("BROWSER") == rig.made_up_browser
              and not any(k.startswith("SPATIAND_LINKS_") for k in kept) and not kept.get("XDG_DATA_DIRS", "").startswith(share),
              {k: kept.get(k) for k in ("PATH", "BROWSER", "XDG_DATA_DIRS")})

        if wanted("launcher"):
            rig.run("launched", "window", window_client + ["lonewin", "300", "200", "8"], background=True)
            for _ in range(50):
                listed = rig.ask("list")
                if "lonewin" in listed:
                    break
                time.sleep(0.1)
            check("a window of an application whose launcher has ended is still that application's, whose menu has the row",
                  any(line.split()[2:] == ["launched", "lonewin"] for line in listed.splitlines()), listed)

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
            rig.stop_room(probe)

        if wanted("opens none"):
            mark = rig.log_size(rig.host_log)
            keeps = rig.start_room("keeps", spatimesh=False)
            rig.wait_log(rig.host_log, "the session opens no links", 60, "the room with no SpatiMesh", mark)
            stays("a session with no SpatiMesh, which says it opens none -> the host", url("opens-none"))
            rig.stop_room(keeps)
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
            # Python waits for what $BROWSER names, as it does not for the xdg-open it runs where there
            # is none: a program that shows its own page this way and serves it after would never.
            for name, link, opened_by in [("a link", "http://localhost:8123/stays-open?code=" + SECRET, "browser"),
                                          ("a page of a program's own", "file://" + os.path.join(work, "stays-open.html"), "host")]:
                on = os.path.join(work, "went-on")
                rig.run("linker", "BROWSER-open", [sys.executable, "-I", "-c", "import sys, webbrowser; went = webbrowser.open(sys.argv[1]); open(sys.argv[2], 'w').write(str(went))", link, on],
                        env={"SPATIAND_LINKS_BROWSER_WAS": None}, background=True)
                settle(5)
                check("Python's webbrowser, %s kept on the host in a browser that stays open -> opened there, and not waited for" % name,
                      os.path.exists(on) and open(on).read() == "True" and len(rig.with_url(opened_by, link)) == 1 and not rig.with_url("device", link),
                      {"went on": os.path.exists(on), "opened": rig.with_url(opened_by, link)})
                if os.path.exists(on):
                    os.unlink(on)
        if wanted("gio"):
            # Neither xdg-open nor BROWSER: only the stand-in entry leads to the opener.
            link = url("gio")
            crosses("gio open, the GIO way through the stand-in entry -> the device, the made-up browser not run", link,
                    ["gio", "open", link], env={"PATH": no_links_bin, "BROWSER": None})
            link = url("gio-cache")
            crosses("gio open where no mimeapps.list names a default, only its folder's mimeinfo.cache -> the device", link,
                    ["gio", "open", link], env={"PATH": no_links_bin, "BROWSER": None}, app="plain")
            rig.launch("own")
            link = url("gio-own")
            crosses("gio open in an application with folders of its own, whose default browser is another -> the device", link,
                    ["gio", "open", link], env={"PATH": no_links_bin, "BROWSER": None}, app="own")
            page = os.path.join(work, "own page.html")
            write(page, "<p>a page of this computer's\n")
            rig.run("own", "gio-page", ["gio", "open", page], env={"PATH": no_links_bin, "BROWSER": None})
            for _ in range(30):
                opened = [r["in"] for r in rig.seen("browser") if any("own%20page" in a or "own page" in a for a in r["argv"])]
                if opened:
                    break
                time.sleep(0.1)
            check("... and a page of this computer's in the browser that is there, from the folder it is found in, where the one before it in the "
                  "list has gone but for its entry", opened == [rig.other_browser], opened)
            link = url("gio-since")
            crosses("... and still in one that was running when that one was started", link,
                    ["gio", "open", link], env={"PATH": no_links_bin, "BROWSER": None})
        if wanted("loopback"):
            stays("a link to this computer (http://localhost:8123/...) -> the host", "http://localhost:8123/cb?code=" + SECRET)
            stays("a link to this computer through gio -> the host, in the made-up browser", "http://127.0.0.1:8124/cb?code=" + SECRET,
                  ["gio", "open", "http://127.0.0.1:8124/cb?code=" + SECRET], env={"PATH": no_links_bin, "BROWSER": None})
            # GIO never needed an xdg-open: a computer may have none.
            without = os.path.join(work, "no-opener")
            os.makedirs(without)
            os.symlink(sys.executable, os.path.join(without, "python3"))
            link = "http://127.0.0.1:8125/cb?code=" + SECRET
            done_ = rig.run("linker", "gio-alone", [shutil.which("gio"), "open", link], env={"PATH": without, "BROWSER": None, "SPATIAND_LINKS_BROWSER_WAS": None})
            settle()
            check("... and so where this computer has no xdg-open", len(rig.with_url("browser", link)) == 1 and not rig.with_url("device", link),
                  {"done": done_, "browser": rig.with_url("browser", link)})
        if wanted("way back"):
            # The application listens on the host's loopback for its sign-in's return; the sign-in
            # crosses with it, and what the device's browser loads at localhost reaches it.
            rig.run("linker", "sign-in listener", [sys.executable, "-I", os.path.join(work, "signin.py"), str(SIGN_IN), rig.records], background=True)
            time.sleep(1)
            link = "https://login.example.com/authorize?client_id=x&code=%s&redirect_uri=http%%3A%%2F%%2Flocalhost%%3A%d%%2Fcb" % (SECRET, SIGN_IN)
            crosses("a sign-in whose redirect_uri is http://localhost:PORT/cb -> the device, with its way back", link)
            check("... the device listens at that port on its own loopback", rig.device.ask(op="open", port=SIGN_IN)["open"])
            back = "http://localhost:%d/cb?code=%s" % (SIGN_IN, SECRET)
            got = rig.device.ask(op="run", argv=[sys.executable, "-I", "-c",
                                                 "import sys, urllib.request; print(urllib.request.urlopen(sys.argv[1], timeout=10).read().decode())", back])
            reached = [r["path"] for r in rig.seen("signin")]
            check("... a request to localhost:PORT made on the device reaches the application on the host, and its answer comes back",
                  got["rc"] == 0 and got["stdout"].strip() == "signed in: /cb?code=" + SECRET and reached == ["/cb?code=" + SECRET],
                  {"answer": got, "reached": reached})
        if wanted("in use"):
            rig.device.ask(op="hold", port=IN_USE)
            mark = rig.log_size(rig.rooms["opens"])
            link = "https://login.example.com/authorize?code=%s&redirect_uri=http://localhost:%d/cb" % (SECRET, IN_USE)
            records = stays("a sign-in whose way back is a port in use on the device -> the host's opener, SpatiMesh not asked", link)
            check("... in the application's environment, by the host's own opener, the room saying why",
                  records and records[0]["links"] == "here" and records[0]["app"] == "linker"
                  and "which is in use on this device" in open(rig.rooms["opens"], errors="replace").read()[mark:], records)
            link += "&launched=1"
            records = stays("... and for an application whose launcher has ended, as VS Code's does", link, app="launched")
            check("... in what the host gave that one", records and records[0]["links"] == "here" and records[0]["app"] == "launched", records)
            mark = rig.log_size(rig.host_log)
            rig.run("linker", "opener-fails", ["xdg-open", link + "&opener-fails=1"])
            said = ""
            for _ in range(50):
                said = open(rig.host_log, errors="replace").read()[mark:]
                if "exit status" in said:
                    break
                time.sleep(0.1)
            check("... and one the host's own opener fails at -> the host's log says how it ended and for which application",
                  any("linker" in line and "ended with exit status: 4" in line for line in said.splitlines()), said)
            rig.device.ask(op="release", port=IN_USE)
        if wanted("silent"):
            # What the host says and what is typed to it goes on for as long as its port is asked for.
            rig.run("linker", "window", window_client + ["keywin", "300", "200", "90", "key"], background=True)
            there = []
            for _ in range(100):
                there = [line.split()[1] for line in rig.tell("opens", "list") if "keywin" in line]
                if there:
                    break
                time.sleep(0.1)
            settle(1)
            link = silent_sign_in("asked")
            began = time.time()
            rig.run("linker", "silent", ["xdg-open", link])
            typed = rig.tell("opens", "type %s x" % " ".join(there))
            while any("keywin" in line for line in rig.tell("opens", "list")) and time.time() < began + 10:
                time.sleep(0.05)
            closed = time.time() - began
            settle(4)
            opened = [round(r["at"] - began, 2) for r in rig.with_url("host", link)]
            check("a sign-in whose way back is a port that says nothing on the device when it is asked -> opened on the host once that had its time",
                  places(link) == on_the_host and 1.9 < opened[0] < 5, {"opened": opened, "places": places(link)})
            check("... and a window there has heard a key and is closed by it meanwhile", typed == ["done"] and closed + 0.5 < (opened or [0])[0],
                  {"typed": typed, "closed": round(closed, 2), "opened": opened})
        if wanted("way back"):
            stays("a sign-in whose redirect_uri is someapp://x -> the host",
                  "https://login.example.com/auth?code=%s&redirect_uri=someapp://x" % SECRET)
        if wanted("long"):
            stays("a link over 2048 bytes -> the host", url("long", "&pad=" + "a" * 2100))
        if wanted("not a link"):
            # By its entry, as a file manager's "Open with" and a menu of applications start it.
            rig.run("linker", "browser", ["gio", "launch", stand_in])
            page = os.path.join(rig.work, "a page of mine.html")
            write(page, "<p>hello\n")
            rig.run("linker", "browser-file", ["gio", "launch", stand_in, page])
            settle()
            began = {kind: sorted(r["argv"] for r in rig.seen(kind) if r["argv"] in ([], [page])) for kind in ("browser", "host", "device")}
            check("the default browser started by its entry with nothing, and with a file -> that browser, once each",
                  began == {"browser": [[], [page]], "host": [], "device": []}, began)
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
            # A program that passes on only the names it knows: PATH and XDG_DATA_DIRS begin with the
            # host's folders, and nothing says so.
            stays("the host's variables gone from the environment, its folders not -> the host's own opener, once, and its browser", url("cleaned"),
                  env=dict.fromkeys(["BROWSER"] + ["SPATIAND_LINKS_" + name for name in ("SOCKET", "APP", "BIN", "SHARE", "BROWSER_WAS", "DATA_DIRS_WAS")]))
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
            at_rest(work)
            os.kill(rig.host.pid, signal.SIGSTOP)
            link = url("held-up")
            began = time.time()
            done_ = rig.run("linker", "held-up", ["xdg-open", link])
            os.kill(rig.host.pid, signal.SIGCONT)
            settle(3)
            # When the host's own opener was started: after the opener's patience (1.5 s), not
            # long after. (What that opener then does -- the system's xdg-open asks the X server
            # of the host held still -- is slower, and not the opener's.)
            handed = [r["at"] - began for r in rig.with_url("host", link)]
            check("the opener asked of a host that does not answer -> the host's own opener within its patience, and not sent later",
                  done_["rc"] == 0 and len(handed) == 1 and 1.4 < handed[0] < 3.0 and not rig.with_url("device", link),
                  {"handed on after": [round(h, 2) for h in handed], "done": done_, "device": rig.with_url("device", link)})
        if wanted("xdg-open"):
            check("the room's log says it opened them, naming their host only (the card is not read here)",
                  "a link to example.com from an application there, opened in SpatiMesh" in open(rig.rooms["opens"], errors="replace").read(), rig.rooms["opens"])

        if wanted("row"):
            # The row, in the snapshot room, which opens a window's menu and presses its rows as a
            # buddy would (tools/window-menu-e2e.py): a window of linker's and one of keeper's on the
            # host, and one of the room's own.
            time.sleep(11)
            rig.run("linker", "window", window_client + ["linkwin", "480", "300", "120"], background=True)
            rig.run("keeper", "window", window_client + ["keepwin", "420", "280", "60"], background=True)
            for _ in range(100):
                listed = rig.ask("list")
                if "linkwin" in listed and "keepwin" in listed:
                    break
                time.sleep(0.2)
            pictures = {name: os.path.join(work, "menu-%s.png" % name) for name in ("row", "after", "keeper", "local")}
            # The room's own window and keeper's each looked at, and put away (Hide, the second
            # row) so as not to stand in front of linker's; then linker's, whose row is pressed.
            steps = ["wait:2",
                     "window:localwin", "head:0,0", "wait:1", "roombar:more", "roomclick", "wait:1", "roomrow:0", "view:%s" % pictures["local"],
                     "roomrow:1", "roomclick", "wait:2",
                     "window:keepwin", "roombar:more", "roomclick", "wait:1", "roomrow:0", "view:%s" % pictures["keeper"],
                     "roomrow:1", "roomclick", "wait:2",
                     "window:linkwin", "roombar:more", "roomclick", "wait:1", "view:%s" % pictures["row"], "roomrow:4", "roomclick", "wait:4",
                     "roombar:more", "roomclick", "wait:1", "roomrow:0", "view:%s" % pictures["after"], "control:b", "wait:1"]
            local = " ".join('"%s"' % part for part in window_client + ["localwin", "400", "300", "200"])
            mark = rig.log_size(rig.host_log)
            menu_log = os.path.join(work, "room-menu.log")
            env, runtime = rig.room_env("menu", True, {
                "SPATIAND_BACKEND": "snapshot", "SPATIAND_SNAPSHOT": os.path.join(work, "menu-room.png"), "SPATIAND_SNAPSHOT_MODE": "flat",
                "SPATIAND_REMOTE": "1", "SPATIAND_REMOTE_WAIT": "20", "SPATIAND_CLIENT": local, "SPATIAND_CLIENT_WAIT": "30",
                "SPATIAND_STEPS": ";".join(steps)})
            rig.device.ask(op="spawn", name="menu", argv=[programs["spatiand"]], env=env, log=menu_log, mkdirs=[runtime])
            rig.rooms["menu"] = menu_log
            rig.wait_log(rig.host_log, "the session opens links: those the applications here open go to it", 60, "the snapshot room", mark)
            # It took the session from the headless room: that one's way back is let go of.
            time.sleep(2)
            check("after the session ends the device's port is closed", not rig.device.ask(op="open", port=SIGN_IN)["open"])
            link = url("row")
            crosses("a link of linker's, while the snapshot room is attached -> the device", link)
            ended = rig.device.ask(op="wait", name="menu", timeout=180)["rc"]
            rows = rows_said(menu_log)
            linker = [r for of, r in rows if of and "linkwin" in of]
            others = [r for of, r in rows if not of or "linkwin" not in of]
            from_host = rig.with_url("host", link)
            check("the row is on linker's window after its link crossed, and on no other window",
                  len(linker) == 2 and linker[0][-1] == "Open link on computer" and len(others) == 4
                  and all("Open link on computer" not in r for r in others),
                  {"rows": rows, "room ended": ended})
            check("... and gone from it once pressed", len(linker) == 2 and "Open link on computer" not in linker[1], linker)
            check("pressed -> the host's own opener ran with that link, in linker's environment, and the row is gone",
                  "its application's last link is opened on its computer, as asked" in open(menu_log, errors="replace").read()
                  and len(from_host) == 1 and from_host[0]["links"] == "here" and from_host[0]["app"] == "linker"
                  # The process the host has as linker's is that opener: what it opens is linker's too.
                  and "linker opens a link to https://example.com here, as the session asked (pid %d)" % from_host[0]["pid"] in open(rig.host_log).read()[mark:],
                  from_host)
            if os.path.exists(pictures["row"]):
                shutil.copy(pictures["row"], KEEP_PICTURE)
                print("      the menu with its row:", KEEP_PICTURE, flush=True)
        rig.stop_room(room)
        room = None

        if wanted("lost"):
            # A device that goes to sleep or out of reach goes without a word, as the room does here,
            # killed: the host goes on sending to it until its connection has been silent for a
            # quarter of a minute.
            def goes_without_a_word():
                mark = rig.log_size(rig.host_log)
                rig.start_room("opens", spatimesh=True)
                rig.wait_log(rig.host_log, "the session opens links: those the applications here open go to it", 60, "the room again", mark)
                time.sleep(1)
                yield
                rig.device.ask(op="signal", name="opens", sig=signal.SIGKILL)
                rig.device.ask(op="wait", name="opens", timeout=5)
                yield

            time.sleep(11)
            device = goes_without_a_word()
            next(device)
            had, lost, launched = url("had"), url("lost"), url("lost-launched")
            crosses("a link of a device's that has it, before it goes out of reach", had)
            next(device)
            mark = rig.log_size(rig.host_log)
            rig.run("linker", "lost", ["xdg-open", lost])
            rig.run("launched", "lost", ["xdg-open", launched])
            settle()
            sent = open(rig.host_log).read()[mark:].count(": sent to the session, for SpatiMesh")
            before = [places(lost), places(launched)]
            for _ in range(300):
                if open(rig.host_log).read()[mark:].count("never said that it had it") == 2:
                    break
                time.sleep(0.1)
            settle()
            after = [places(lost), places(launched)]
            check("links sent to a device that had gone without a word -> opened on the host once it knows, each once",
                  sent == 2 and before == [in_no_place] * 2 and after == [on_the_host] * 2, {"sent": sent, "before": before, "after": after})
            check("... each in its application's environment, one of them of an application that has ended itself",
                  [[(r["links"], r["app"]) for r in rig.with_url("host", link)] for link in (lost, launched)] == [[("here", "linker")], [("here", "launched")]],
                  [rig.with_url("host", link) for link in (lost, launched)])
            check("... and the one that device had is left alone", places(had) == on_the_device, places(had))
            # Another device takes the session over from one that has gone and is not yet known to
            # have: it says that it opens links, but is one built before a session said what it has.
            device = goes_without_a_word()
            next(device)
            next(device)
            link = url("taken-over")
            rig.run("linker", "taken-over", ["xdg-open", link])
            asked = time.time()
            mark = rig.log_size(rig.host_log)
            probe = rig.start_probe("--links")
            rig.wait_log(rig.host_log, "the session opens links: those the applications here open go to it", 30, "the probe session", mark)
            took = time.time() - asked
            settle()
            check("another device takes over from one that had gone -> the link that one never had is opened on the host, at once and once",
                  took < 12 and places(link) == on_the_host, {"seconds": round(took, 1), "opened": places(link)})
            link = url("older-device")
            mark = rig.log_size(rig.host_log)
            rig.run("linker", "older-device", ["xdg-open", link])
            rig.wait_log(os.path.join(work, "probe.log"), link, 10, "the link at the older device")
            rig.stop_room(probe)
            rig.wait_log(rig.host_log, " left", 40, "the end of the older device's session", mark)
            settle()
            check("a device built before it could say what it has -> nothing is opened on the host when its session ends",
                  places(link) == in_no_place and "never said that it had it" not in open(rig.host_log).read()[mark:], places(link))

        # A room with no display to show itself on -- a phone whose glasses are unplugged, a Deck
        # that makes its displays ready -- goes on with its sessions, and what they bring waits.
        def attach():
            mark = rig.log_size(rig.host_log)
            rig.start_room("opens", spatimesh=True)
            rig.wait_log(rig.host_log, "the session opens links: those the applications here open go to it", 60, "the room once more", mark)
            time.sleep(1)

        def with_no_display(case):
            """Two links, of an application and of one whose launcher has ended, sent as the room has none."""
            rig.device.ask(op="still", name="opens", still=True)
            links = [url("waits-%s-%s" % (case, app)) for app in ("linker", "launched")]
            mark = rig.log_size(rig.host_log)
            for app, link in zip(("linker", "launched"), links):
                rig.run(app, "waits", ["xdg-open", link])
            settle()
            sent = open(rig.host_log).read()[mark:].count(": sent to the session, for SpatiMesh")
            assert (sent, [places(link) for link in links]) == (2, [in_no_place] * 2), (sent, [places(link) for link in links])
            return links

        def display_comes():
            rig.device.ask(op="still", name="opens", still=False)

        if wanted("waits"):
            time.sleep(11)
            attach()
            had = with_no_display("shown")
            display_comes()
            settle()
            after = [places(link) for link in had]
            check("links that wait for a room with no display -> opened on the device when it has one, each once", after == [on_the_device] * 2, after)
            links = with_no_display("taken-over")
            asked = time.time()
            mark = rig.log_size(rig.host_log)
            probe = rig.start_probe("--links")
            rig.wait_log(rig.host_log, "the session opens links: those the applications here open go to it", 30, "the probe session", mark)
            took = time.time() - asked
            settle()
            before = [places(link) for link in links]
            display_comes()
            settle()
            after = [places(link) for link in links]
            check("... when another device has taken the session over -> on the host, at once, and not on the device as its display comes",
                  took < 12 and before == [on_the_host] * 2 and after == [on_the_host] * 2, {"seconds": round(took, 1), "before": before, "after": after})
            check("... and those the first device was given are left alone", [places(link) for link in had] == [on_the_device] * 2, [places(link) for link in had])
            rig.stop_room(probe)
            rig.stop_room("opens")
            attach()
            links = with_no_display("asleep")
            mark = rig.log_size(rig.host_log)
            rig.device.ask(op="signal", name="opens", sig=signal.SIGSTOP)
            rig.wait_log(rig.host_log, "never said that it had it", 30, "the end of the sleeping device's session", mark)
            settle()
            before = [places(link) for link in links]
            mark = rig.log_size(rig.host_log)
            display_comes()
            rig.device.ask(op="signal", name="opens", sig=signal.SIGCONT)
            rig.wait_log(rig.host_log, "the session opens links: those the applications here open go to it", 30, "the device awake", mark)
            settle()
            after = [places(link) for link in links]
            check("... when the device sleeps until its session is over -> on the host, and not on the device as it wakes with a display",
                  before == [on_the_host] * 2 and after == [on_the_host] * 2, {"before": before, "after": after})
            links = with_no_display("stopped")
            rig.device.ask(op="signal", name="opens", sig=signal.SIGTERM)
            display_comes()
            rig.device.ask(op="wait", name="opens", timeout=10)
            settle()
            after = [places(link) for link in links]
            check("... when the room is stopped -> on the host, each once", after == [on_the_host] * 2, after)

        if wanted("install"):
            got = install_script(rig.host_env["XDG_RUNTIME_DIR"])
            running = {line.split()[2] for line in rig.ask("running").splitlines() if line.startswith("program ")}
            check("the install script, with applications running in the host, some with no window and one left by its launcher -> not restarted, and it says which",
                  not got["restarted"] and "    plain, with no window: python3 (pid " in got["said"] and running >= {"linker", "keeper", "plain", "launched"}
                  and all("    " + app in got["said"] for app in running), (sorted(running), got))
            runtime = "/run/user/%d/install" % rig.uid
            os.makedirs(runtime + "/spatiand-host")
            answers = socket.socket(socket.AF_UNIX)
            answers.bind(runtime + "/spatiand-host/control")
            answers.listen(1)
            kept = []

            def answered(answer, then_closes):
                kept.append(answers.accept()[0])
                kept[-1].sendall(answer)
                if then_closes:
                    kept[-1].shutdown(socket.SHUT_RDWR)

            window, program = b"window 3 linker a page\n", b"program 7 linker python3\n"
            for name, answer, closes, restarted in [
                    ("says that nothing is open -> restarted", b"end\nend\n", False, True),
                    ("has a window open -> not restarted", window + b"end\n" + program + b"end\n", False, False),
                    ("does not answer to the end -> not restarted", b"end\n" + program, False, False),
                    ("closes before it has answered -> not restarted", b"end\n", True, False),
                    ("was built before it could say what runs without a window -> not restarted", b"end\n", False, False)]:
                threading.Thread(target=answered, args=(answer, closes), daemon=True).start()
                got = install_script(runtime)
                check("the install script, of a running host that " + name, got["restarted"] == restarted, got)

        if wanted("host gone"):
            rig.stop(rig.host)
            link = url("host-gone")
            done_ = rig.run("linker", "host-gone", ["xdg-open", link])
            settle()
            check("the opener asked with the host stopped -> the host's own opener, at once",
                  done_["rc"] == 0 and done_["seconds"] < 2.5 and len(rig.with_url("host", link)) == 1, done_)

        if wanted("host ends"):
            def host_comes_back():
                mark = rig.log_size(rig.host_log)
                rig.start_host()
                rig.wait_log(rig.host_log, "the session opens links: those the applications here open go to it", 30, "the room to come back", mark)
                rig.launch_again("linker", "launched")

            # What waits at a device as the host itself ends: stopped, as systemd stops it, or killed.
            rig.stop(rig.host)
            rig.start_host()
            rig.launch_again("linker", "launched")
            attach()
            links = with_no_display("host-stopped") + [silent_sign_in("host-stopped")]
            rig.run("linker", "silent", ["xdg-open", links[-1]])
            asked = time.time()
            rig.stop(rig.host)
            took = time.time() - asked
            settle()
            before = [places(link) for link in links]
            display_comes()
            settle()
            after = [places(link) for link in links]
            check("links that wait for a room with no display when the host is stopped, and one whose port is being asked for there -> on the device when it has one, each once",
                  took < 3 and before == [in_no_place] * 3 and after == [on_the_device] * 3, {"seconds": round(took, 1), "before": before, "after": after})
            host_comes_back()
            links = with_no_display("no-room") + [url("no-room-%d" % n) for n in range(6)] + [silent_sign_in("no-room")]
            for n, link in enumerate(links[2:]):
                if n == 3:
                    time.sleep(11)  # it sends five in ten seconds
                rig.run("linker", "no-room", ["xdg-open", link])
            mark = rig.log_size(rig.rooms["opens"])
            rig.stop(rig.host)
            display_comes()
            settle()
            after = [places(link) for link in links]
            said = [line for line in open(rig.rooms["opens"], errors="replace").read()[mark:].splitlines() if "https://login.example.com" in line]
            check("... when it is stopped and as many of its links wait there as may -> one whose port is being asked for nowhere, which the device says, and the others there",
                  after == [on_the_device] * 8 + [in_no_place] and len(said) == 1 and "is opened nowhere" in said[0], {"after": after, "said": said})
            host_comes_back()
            links = with_no_display("host-killed")
            mark = rig.log_size(rig.rooms["opens"])
            rig.host.kill()
            rig.wait_log(rig.rooms["opens"], "2 of its links waiting to be opened here", 30, "the room to give up on the host", mark)
            display_comes()
            settle()
            after = [places(link) for link in links]
            check("... when it is killed, which nobody is told -> nowhere, and so never twice", after == [in_no_place] * 2, after)
            rig.stop_room("opens")

        # Over the whole run, sessions that ended with links they had among it.
        both = {link for r in rig.seen("device") for link in r["argv"] if "://" in link and rig.with_url("host", link)}
        check("no link was opened on the device and on the host, but the one whose row was pressed", both <= {url("row")}, both)
        logs = [rig.host_log] + list(rig.rooms.values())
        check("no log carries a link whole", not any(SECRET in open(l, errors="replace").read() for l in logs),
              [l for l in logs if SECRET in open(l, errors="replace").read()])
    finally:
        for p in rig.procs:
            try:
                os.kill(p.pid, signal.SIGCONT)
            except OSError:
                pass
            rig.stop(p, wait=5)
        try:
            rig.device.ask(op="quit")
        except (OSError, SystemExit, ValueError):
            pass
        # The applications the host started, in groups of their own: everything left in this
        # sandbox's process numbers but this script goes with it, as the sandbox does.
    bad = [n for n, ok in results if not ok]
    print("\n%d of %d passed" % (len(results) - len(bad), len(results)))
    for b in bad:
        print("  failed:", b)
    return 1 if bad else 0


if __name__ == "__main__":
    args = sys.argv[1:]
    if args and args[0] == "--device":
        sys.exit(device_agent(args[1], args[2]))
    if args and args[0] == "--inside":
        work, run, folder = args[1], args[2], args[3]
        only = args[5].split(",") if len(args) > 5 and args[4] == "--only" else []
        sys.exit(inside(work, folder, run, only))
    if not args:
        sys.exit(__doc__)
    args[0] = os.path.abspath(args[0])
    sys.exit(sealed(args))
