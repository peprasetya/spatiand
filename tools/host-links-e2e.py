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
                     is seen, not assumed. The applications it starts, "linker", "keeper"
                     (SPATIAND_LINKS=here), "plain" (a home where nobody chose a default browser), "own"
                     (a home where another one was chosen, after one that is there no more), "bare"
                     (nothing on its PATH) and "launched", whose launcher ends as it starts,
                     run the commands they are given: xdg-open, Python's
                     webbrowser and gio are real programs opening links inside an application the
                     host started; a sign-in's made-up listener, and a window
                     (tools/window-menu-e2e.py's client), are theirs too.
                     And **a session bus of its own** (dbus-daemon), for the links asked of the desktop
                     portal: by gdbus, gio and the system's own xdg-open as in a Flatpak, and by a
                     client that writes down all it sees. On it a desktop's own portal, made up, for
                     the bus to start as it would the real one; the user manager, made up; and on a
                     second bus (DBUS_SYSTEM_BUS_ADDRESS) logind, made up: they say of a desktop what
                     the rig has them say, in the shapes the real ones answered in on 2026-12-22. The
                     real buses are never asked. One more application, "boxed", is what a Flatpak is to
                     the host: a process with nothing left of its environment, and another that has
                     left its parents, which asks. (No Flatpak or Snap is installed where this was
                     written, and no desktop logged in: neither is in here.)
                     And **strangers**, which the rig starts and not the host, and which mean harm: one that
                     says it is an application of the host's and brings an opener of its own, one that
                     answers in the bus's place, and some that ask for more, or for longer things, than
                     anybody has to: on the bus, and of the host itself, at its own socket, where
                     another host of its own is asked, which may have a gigabyte of memory and no more. And
                     a way to the bus that the rig can cut.
                     On the second bus RTKit too, made up, for the threads asked of the portal: it
                     writes down what it is asked and gives nobody a priority. A real PipeWire and its
                     pw-cat ask it, with the settings they are installed with, and what it hears of
                     them through the host is held against what it hears where nobody has the name.
    a sandbox        inside the host side's process numbers and with others of its own, as a Flatpak's
                     programs have: for whether the host tells one that asks from there.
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
import collections, ctypes, errno, json, os, re, resource, secrets, select, selectors, shutil, signal, socket, struct, subprocess, sys, tempfile, threading, time, wave

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
from scratch_dir import done, scratch  # noqa: E402  (a rig's files go on disk, not in /tmp's memory)
try:
    import dbus
except ImportError:  # said when it is wanted, on the host side
    dbus = None

PORT = 48410          # the host's session port (and the one after it, its side link)
SIGN_IN = 48731       # a made-up application's sign-in listener, on the host's loopback
SIGN_IN_PORTAL = 48735  # and one whose link is asked of the desktop portal
IN_USE = 48732        # a port the device has in use already
SILENT = 48733        # one that may be listened at there and says nothing when it is asked (LED)
FULL = 48734          # where that one leads
SECRET = "SECRET4242"  # in every link: no log may carry it
KEEP_PICTURE = "/home/paulus/data/spatiand/host-links-menu.png"


def bwrap(run, work, within=()):
    """A sandbox. `within`: made in the user and the process numbers of another, these two."""
    uid = os.getuid()
    within = [str(a) for a in ("--userns", within[0], "--pidns", within[1])] if within else []
    return ["bwrap", *within, "--dev-bind", "/", "/", "--tmpfs", "/tmp", "--tmpfs", "/run/user/%d" % uid,
            "--bind", run, run, "--proc", "/proc", "--bind", work, work,
            # No gamepad of the sealed host's in the machine's own list of devices.
            "--ro-bind", "/dev/null", "/dev/uinput",
            "--unshare-net", "--unshare-ipc", "--unshare-pid", "--die-with-parent"]


def sealed(argv):
    """Run this script again in two sandboxes: the device side, and the host side, which drives it --
    and has a third inside its own (none may be made from in there), which it drives too."""
    keep = "--keep" in argv
    argv = [a for a in argv if a != "--keep"]
    # For each program that is started from here on. One that keeps all it is sent, as this host once did, ends
    # then by itself, and does not take the memory of everybody else on this computer.
    resource.setrlimit(resource.RLIMIT_DATA, (4 << 30, 4 << 30))
    # What is running already, for the record: nothing of it is touched, and nothing here can reach
    # it (their own networks, process numbers and runtime folders).
    print("already running here:", subprocess.run(["pgrep", "-a", "spatiand"], capture_output=True, text=True).stdout.strip() or "nothing")
    work = tempfile.mkdtemp(prefix="hle-", dir=scratch("host-links-e2e"))
    # Sockets: the device side's, and the relay's two ends. In memory, and small.
    run = os.path.join("/run/user/%d" % os.getuid(), "hle-" + secrets.token_hex(4))
    os.makedirs(run, mode=0o700)
    # Mounted out here, as in there nothing may be.
    never = NeverWrittenBack(os.path.join(run, "never")) if shutil.which("fusermount3") else None
    me = [sys.executable, "-I", os.path.abspath(__file__)]

    def agent(which, **more):
        return subprocess.Popen(bwrap(run, work, more.get("pass_fds", ())) + me + ["--" + which, work, run],
                                stdout=open(os.path.join(work, which + "-agent.log"), "w"), stderr=subprocess.STDOUT, **more)

    def until(name, host=None):
        for _ in range(100):
            if os.path.exists(os.path.join(run, name)) or (host and host.poll() is not None):
                return
            time.sleep(0.1)

    def ended(*_):
        sys.exit(143)
    signal.signal(signal.SIGTERM, ended)  # in the middle: with everything that this has started and mounted
    procs = [agent("device")]
    try:
        until("device.sock")
        reader, writer = os.pipe()
        host = subprocess.Popen(bwrap(run, work) + ["--info-fd", str(writer)] + me + ["--inside", work, run] + argv, pass_fds=[writer])
        procs.append(host)
        os.close(writer)
        with os.fdopen(reader) as said:
            child = json.loads(said.read() or "{}").get("child-pid")
        until("relay-a.sock", host)
        if child and host.poll() is None:
            within = [os.open("/proc/%d/ns/%s" % (child, kind), os.O_RDONLY) for kind in ("user", "pid")]
            procs.append(agent("sandbox", pass_fds=within))
        code = host.wait()
    except SystemExit as why:
        code = why.code
    finally:
        for proc in procs:
            if proc.poll() is None:
                proc.terminate()
            try:
                proc.wait(timeout=10)
            except subprocess.TimeoutExpired:
                proc.kill()
                proc.wait()
        if never:
            never.end()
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


class NeverWrittenBack:
    """A file system of this account's own, mounted by fusermount3, on which every name is a file of one
    page. What a program writes there is never written back. So one that has written to a page, and maps that
    file once more in the way the file system asks for, waits for the page with its own memory locked, and
    whoever reads that memory waits with it, `ps` and `pgrep -f` too: `lock` of `LOCK`. All are let go when
    somebody looks for `let-go` there, or after a minute: until then nothing can end such a program."""

    def __init__(self, where):
        os.mkdir(where)
        ours, theirs = socket.socketpair()
        subprocess.run(["fusermount3", "-o", "rw,nosuid,nodev,fsname=host-links-e2e", "--", where],
                       env=dict(os.environ, _FUSE_COMMFD=str(theirs.fileno())), pass_fds=[theirs.fileno()], check=True)
        self.where, self.files, self.opened, self.held = where, [b""], collections.Counter(), []
        self.fuse = socket.recv_fds(ours, 1, 1)[1][0]
        threading.Thread(target=self.serve, daemon=True).start()

    def answer(self, unique, body=b"", error=0):
        try:
            os.write(self.fuse, struct.pack("<IiQ", 16 + len(body), -error, unique) + body)
        except OSError:
            pass  # whoever asked has gone

    def let_go(self):
        held, self.held = self.held, []
        for unique in held:
            self.answer(unique, struct.pack("<II", 4096, 0))

    def attributes(self, node):
        mode, size = (0o40700, 0) if node == 1 else (0o100600, 4096)
        return struct.pack("<QQQQQQIIIIIIIIII", node, size, 8, 0, 0, 0, 0, 0, 0, mode, 1, os.getuid(), os.getgid(), 0, 4096, 0)

    def serve(self):
        # The kernel's own numbers (linux/fuse.h): what is asked, and the shapes of what it wants to hear.
        while True:
            try:
                asked = os.read(self.fuse, 1 << 20)
            except OSError:
                return  # unmounted
            _, what, unique, node = struct.unpack_from("<IIQQ", asked)
            if what == 26:  # INIT
                self.answer(unique, struct.pack("<IIIIHHIIHHI", 7, 31, 0, 0, 12, 9, 131072, 1, 32, 0, 0) + bytes(28))
            elif what == 1:  # LOOKUP
                name = asked[40:].split(b"\0")[0]
                if name == b"let-go":
                    self.let_go()
                    self.answer(unique, error=2)
                    continue
                if name not in self.files:
                    self.files.append(name)
                node = self.files.index(name) + 1
                self.answer(unique, struct.pack("<QQQQII", node, 0, 60, 60, 0, 0) + self.attributes(node))
            elif what == 3:  # GETATTR
                self.answer(unique, struct.pack("<QII", 60, 0, 0) + self.attributes(node))
            elif what == 14:  # OPEN: from the second time on "straight to the file system"; what is in memory stays
                self.opened[node] += 1
                self.answer(unique, struct.pack("<QII", 0, 2 | (self.opened[node] > 1), 0))
            elif what == 15:  # READ
                self.answer(unique, bytes(4096))
            elif what == 16:  # WRITE
                self.held.append(unique)
                late = threading.Timer(60, self.let_go)
                late.daemon = True
                late.start()
            elif what in (18, 25):  # RELEASE, FLUSH
                self.answer(unique)
            elif what not in (2, 36, 42):  # FORGET, INTERRUPT and BATCH_FORGET want no answer
                self.answer(unique, error=38)

    def end(self):
        self.let_go()
        subprocess.run(["fusermount3", "-u", "-z", self.where])


class Relay:
    """One end of the join between the two sides' networks: the session's UDP, each datagram on a
    Unix socket with its flow and port before it. The device's end listens at the host's ports on
    its loopback; the host's end sends each flow on from a socket of its own to the same port on its
    loopback, and what comes back goes back the same way. Each way on a thread of its own: a send to
    the other end waits while that one has more than it can hold, and two ends that both waited, and
    read nothing meanwhile, would wait for good."""

    def __init__(self, run, side, ports=()):
        self.side = side
        self.unix = socket.socket(socket.AF_UNIX, socket.SOCK_DGRAM)
        self.unix.bind(os.path.join(run, "relay-%s.sock" % side))
        self.peer = os.path.join(run, "relay-%s.sock" % ("b" if side == "a" else "a"))
        self.select = selectors.DefaultSelector()
        self.flows = {}
        self.known = {}
        for port in ports:
            listener = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
            listener.bind(("127.0.0.1", port))
            self.select.register(listener, selectors.EVENT_READ, ("listen", port))
        for way in (self.arrives, self.leaves):
            threading.Thread(target=way, daemon=True).start()

    def send(self, flow, port, data):
        try:
            self.unix.sendto(struct.pack("!IH", flow, port) + data, self.peer)
        except OSError:
            pass  # the other end not there yet: QUIC sends again

    def arrives(self):
        """From the other end, to this side's network, where nothing waits."""
        while True:
            try:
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
            except OSError:
                pass

    def leaves(self):
        """And from there to the other end."""
        while True:
            for key, _ in self.select.select():
                kind, what = key.data
                try:
                    if kind == "listen":
                        data, address = key.fileobj.recvfrom(1 << 17)
                        flow = self.known.get((what, address))
                        if flow is None:
                            flow = len(self.known) + 1
                            self.flows[flow] = (key.fileobj, what, address)
                            self.known[(what, address)] = flow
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


def agent_of(which, run):
    """The device side, which is the relay's end too, or the sandbox: whatever the host side asks of it
    over a socket."""
    if which == "device":
        Relay(run, "b", ports=(PORT, PORT + 1))
        os.makedirs("/tmp/.X11-unix", mode=0o1777)
        os.chmod("/tmp/.X11-unix", 0o1777)
    procs, held = {}, {}
    server = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    server.bind(os.path.join(run, which + ".sock"))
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


class Agent:
    """The device side, or the sandbox, as the host side drives it."""

    def __init__(self, run, which):
        self.which = which
        path = os.path.join(run, which + ".sock")
        for _ in range(100):
            if os.path.exists(path):
                break
            time.sleep(0.1)
        self.sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        self.sock.connect(path)
        self.stream = self.sock.makefile("rw")

    def ask(self, **asked):
        self.stream.write(json.dumps(asked) + "\n")
        self.stream.flush()
        answer = json.loads(self.stream.readline())
        if "error" in answer:
            raise SystemExit("the %s side: %s" % (self.which, answer["error"]))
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
                json.dump({"rc": r.returncode, "seconds": time.time() - began, "stderr": r.stderr[-2000:], "stdout": r.stdout[-4000:]}, out)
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
          "app": os.environ.get("SPATIAND_REMOTE_APP"), "preload": os.environ.get("LD_PRELOAD"), "pid": os.getpid(), "at": time.time(), "in": os.getcwd()}
name = os.path.join(folder, "%%s-%%d-%%d.json" %% (kind, os.getpid(), time.time_ns()))
with open(name + ".new", "w") as f:
    json.dump(record, f)
os.rename(name + ".new", name)
# As the real one does where it finds nothing to open an address with: the whole of it.
print("xdg-open: no method available for opening '%%s'" %% " ".join(sys.argv[1:]), file=sys.stderr, flush=True)
%s
'''

# --- the desktop portal's part: python3's dbus and gi, as a desktop's own programs would be ---

PORTAL = "org.freedesktop.portal.Desktop"
PORTAL_PATH = "/org/freedesktop/portal/desktop"
NOTICES = "org.freedesktop.Notifications"

# How long nothing happens, where it is counted what wakes all the same.
AT_REST = 10

# Who says whether a desktop is logged in, made up: logind on the system bus and the user manager on
# the session bus, answering in the real ones' shapes and telling only what those tell. And RTKit, on the
# system bus once it is told to be there. It does what it is told on its input, a JSON object a line, and
# says back how many questions about a desktop it has been asked, and what of RTKit since the last line.
SAYS = r'''
import json, os, re, sys
import dbus, dbus.service, dbus.mainloop.glib
from gi.repository import GLib
dbus.mainloop.glib.DBusGMainLoop(set_as_default=True)
method, signal = dbus.service.method, dbus.service.signal
session_bus, system_bus = (dbus.bus.BusConnection(a) for a in sys.argv[1:3])
PROPERTIES = "org.freedesktop.DBus.Properties"
LOGIND, MANAGER = "org.freedesktop.login1.Manager", "org.freedesktop.systemd1.Manager"
now = {"asked": 0, "subscribed": False, "environment": ["HOME=/home/someone", "PATH=/usr/bin"], "unit": None, "rtkit": None, "slow": 0}
sessions, limits, threads = {}, [], []
RTKIT = "org.freedesktop.RealtimeKit1"

class Session(dbus.service.Object):
    def __init__(self, id, is_):
        self.id, self.is_ = id, dict({"Type": "tty", "Class": "user", "State": "active", "Leader": 0, "uid": os.getuid()}, **is_)
        self.path = "/org/freedesktop/login1/session/" + ("_%02x" % ord(id[0]) + id[1:] if id[0].isdigit() else id)
        super().__init__(system_bus, self.path)
    @method(PROPERTIES, in_signature="s", out_signature="a{sv}")
    def GetAll(self, interface):
        now["asked"] += 1
        uid = self.is_["uid"]
        return {"Id": self.id, "User": dbus.Struct((dbus.UInt32(uid), dbus.ObjectPath("/org/freedesktop/login1/user/_%d" % uid)), signature="uo"),
                "Name": "someone", "Timestamp": dbus.UInt64(1766440000000000), "VTNr": dbus.UInt32(0), "Remote": dbus.Boolean(True),
                "Seat": dbus.Struct(("", dbus.ObjectPath("/")), signature="so"), "Type": self.is_["Type"], "Class": self.is_["Class"],
                "Leader": dbus.UInt32(self.is_["Leader"]),
                "Active": dbus.Boolean(self.is_["State"] == "active"), "State": self.is_["State"], "IdleHint": dbus.Boolean(False)}
    @signal(PROPERTIES, signature="sa{sv}as")
    def PropertiesChanged(self, interface, changed, gone):
        pass

class Logind(dbus.service.Object):
    @method(LOGIND, out_signature="a(susso)")
    def ListSessions(self):
        now["asked"] += 1
        return [(s.id, dbus.UInt32(s.is_["uid"]), "someone", "", dbus.ObjectPath(s.path)) for s in sessions.values()]
    @signal(LOGIND, signature="so")
    def SessionNew(self, id, path):
        pass
    @signal(LOGIND, signature="so")
    def SessionRemoved(self, id, path):
        pass

UNIT = "/org/freedesktop/systemd1/unit/graphical_2dsession_2etarget"
class Unit(dbus.service.Object):
    @signal(PROPERTIES, signature="sa{sv}as")
    def PropertiesChanged(self, interface, changed, gone):
        pass

class Manager(dbus.service.Object):
    @method(MANAGER)
    def Subscribe(self):
        now["asked"] += 1
        now["subscribed"] = True
    @method(MANAGER, in_signature="asas", out_signature="a(ssssssouso)", async_callbacks=("ok", "no"))
    def ListUnitsByPatterns(self, states, patterns, ok, no):
        now["asked"] += 1
        unit = now["unit"]
        said = [("graphical-session.target", "Current graphical user session", "loaded", unit[0], "dead", "", dbus.ObjectPath(UNIT),
                 dbus.UInt32(41 if unit[1] else 0), unit[1], dbus.ObjectPath("/"))] if unit else []
        GLib.timeout_add(int(now["slow"] * 1000), lambda: ok(said)) if now["slow"] else ok(said)
    @method(PROPERTIES, in_signature="ss", out_signature="v")
    def Get(self, interface, name):
        now["asked"] += 1
        return dbus.Array(now[name.lower()], signature="s")
    @signal(MANAGER, signature="so")
    def UnitNew(self, id, path):
        pass

# As rtkit-daemon 0.14 has them. A thread is written down by its numbers, by its process's name and its
# own, with the time limit its process has set itself, and who asked.
class Rtkit(dbus.service.Object):
    LIMITS = {"MaxRealtimePriority": dbus.Int32(20), "MinNiceLevel": dbus.Int32(-15), "RTTimeUSecMax": dbus.Int64(200000)}
    @method(PROPERTIES, in_signature="ss", out_signature="v", async_callbacks=("ok", "no"))
    def Get(self, interface, name, ok, no):
        limits.append(str(name))
        if now["rtkit"] != "silent":
            ok(self.LIMITS[name]) if interface == RTKIT and name in self.LIMITS else no(dbus.DBusException("Unknown property", name="org.freedesktop.DBus.Error.UnknownProperty"))
    @method(PROPERTIES, in_signature="s", out_signature="a{sv}", async_callbacks=("ok", "no"))
    def GetAll(self, interface, ok, no):
        limits.append("all")
        if now["rtkit"] != "silent":
            ok(self.LIMITS)
    def asked(self, call, process, thread, priority, sender, ok, no):
        def of(path, line=r"(.*)"):
            try:
                return re.search(line, open("/proc/%d/%s" % (process, path)).read()).group(1).strip()
            except OSError as e:
                return str(e)
        by = system_bus.call_blocking("org.freedesktop.DBus", "/org/freedesktop/DBus", "org.freedesktop.DBus", "GetConnectionUnixProcessID", "s", (sender,))
        threads.append({"call": call, "process": int(process), "thread": int(thread), "priority": int(priority), "by": int(by),
                        "names": [of("comm"), of("task/%d/comm" % (thread or process))], "limit": of("limits", r"Max realtime timeout\s+(\S+)")})
        if now["rtkit"] == "grants":
            ok()
        elif now["rtkit"] == "refuses":
            no(dbus.DBusException("Operation not permitted", name="org.freedesktop.DBus.Error.AccessDenied"))
    @method(RTKIT, in_signature="ttu", sender_keyword="sender", async_callbacks=("ok", "no"))
    def MakeThreadRealtimeWithPID(self, process, thread, priority, ok, no, sender):
        self.asked("realtime", process, thread, priority, sender, ok, no)
    @method(RTKIT, in_signature="tti", sender_keyword="sender", async_callbacks=("ok", "no"))
    def MakeThreadHighPriorityWithPID(self, process, thread, priority, ok, no, sender):
        self.asked("high priority", process, thread, priority, sender, ok, no)

names = [dbus.service.BusName("org.freedesktop.login1", system_bus), dbus.service.BusName("org.freedesktop.systemd1", session_bus)]
rtkit = Rtkit(system_bus, "/org/freedesktop/RealtimeKit1")
logind = Logind(system_bus, "/org/freedesktop/login1")
manager, unit = Manager(session_bus, "/org/freedesktop/systemd1"), Unit(session_bus, UNIT)

def told(*_):
    line = sys.stdin.readline()
    if not line:
        os._exit(0)
    say = json.loads(line)
    if "session" in say:                      # begun, changed, or (ended) gone
        id, is_ = say["session"], say.get("now", {})
        if say.get("ended"):
            gone = sessions.pop(id)
            gone.remove_from_connection()
            logind.SessionRemoved(id, dbus.ObjectPath(gone.path))
        elif id in sessions:
            sessions[id].is_.update(is_)
            # A session that begins to close is told of to nobody: as systemd 259 has it.
            changed = {k: v for k, v in is_.items() if k != "State"}
            if changed:
                sessions[id].PropertiesChanged("org.freedesktop.login1.Session", changed, dbus.Array([], signature="s"))
        else:
            sessions[id] = Session(id, is_)
            logind.SessionNew(id, dbus.ObjectPath(sessions[id].path))
    if "unit" in say:                         # [its state, its job], first loaded or changed
        new, now["unit"] = now["unit"] is None, say["unit"]
        if now["subscribed"]:
            if new:
                manager.UnitNew("graphical-session.target", dbus.ObjectPath(UNIT))
            else:
                unit.PropertiesChanged("org.freedesktop.systemd1.Unit", {"ActiveState": say["unit"][0]}, dbus.Array([], signature="s"))
    if "environment" in say:                  # which the user manager tells nobody
        now["environment"] = say["environment"]
    now["slow"] = say.get("slow", now["slow"])  # for so long it has other things to do
    for name, there in say.get("names", {}).items():  # gone, as while its package is upgraded, or back
        bus = system_bus if name.endswith("login1") else session_bus
        bus.request_name(name) if there else bus.release_name(name)
    if "rtkit" in say:                        # what it does about a thread, "silent", or None: not there
        now["rtkit"] = say["rtkit"]
        system_bus.request_name(RTKIT) if now["rtkit"] else system_bus.release_name(RTKIT)
    session_bus.flush(), system_bus.flush()
    print(json.dumps({"asked": now["asked"], "limits": limits, "threads": threads}), flush=True)
    del limits[:], threads[:]
    return True
GLib.io_add_watch(0, GLib.IO_IN | GLib.IO_HUP, told)
print("{}", flush=True)
GLib.MainLoop().run()
'''

# A desktop's own portal, made up: it asks for the name as xdg-desktop-portal does -- to be taken from
# it, never taking it from another -- and gives up if somebody has it, or takes it. It writes down that it
# was started, each link it is asked for, and that it lost the name.
THEIRS = r'''
import json, os, sys, time
import dbus, dbus.service, dbus.mainloop.glib
from gi.repository import GLib
dbus.mainloop.glib.DBusGMainLoop(set_as_default=True)
def record(**what):
    name = os.path.join(sys.argv[2], "theirs-%d-%d.json" % (os.getpid(), time.time_ns()))
    with open(name + ".new", "w") as f:
        json.dump(dict({"argv": []}, **what), f)
    os.rename(name + ".new", name)
bus = dbus.bus.BusConnection(sys.argv[1])
got = bus.request_name("org.freedesktop.portal.Desktop", dbus.bus.NAME_FLAG_ALLOW_REPLACEMENT | dbus.bus.NAME_FLAG_DO_NOT_QUEUE)
record(started=True, got=got == dbus.bus.REQUEST_NAME_REPLY_PRIMARY_OWNER)
if got != dbus.bus.REQUEST_NAME_REPLY_PRIMARY_OWNER:
    sys.exit(1)
def lost(name):
    if name == "org.freedesktop.portal.Desktop":
        record(lost=True)
        os._exit(0)
bus.add_signal_receiver(lost, "NameLost", "org.freedesktop.DBus")
class Portal(dbus.service.Object):
    @dbus.service.method("org.freedesktop.portal.OpenURI", in_signature="ssa{sv}", out_signature="o", sender_keyword="sender")
    def OpenURI(self, parent, uri, options, sender):
        record(argv=[uri])
        path = "/org/freedesktop/portal/desktop/request/%s/%s" % (sender[1:].replace(".", "_"), options.get("handle_token", "t"))
        def respond():
            m = dbus.lowlevel.SignalMessage(path, "org.freedesktop.portal.Request", "Response")
            m.append(dbus.UInt32(0), dbus.Dictionary({}, signature="sv"), signature="ua{sv}")
            m.set_destination(sender)
            bus.send_message(m)
        GLib.idle_add(respond)
        return dbus.ObjectPath(path)
    @dbus.service.method("org.freedesktop.portal.Settings", in_signature="ss", out_signature="v")
    def Read(self, namespace, key):
        return dbus.UInt32(1)
Portal(bus, "/org/freedesktop/portal/desktop")
GLib.MainLoop().run()
'''

# A desktop's own notification server, made up: it asks for the name once, as LXQt's does, and ends if somebody has it.
# What it is told is a line here.
NOTIFIED = r'''
import sys
import dbus, dbus.service, dbus.mainloop.glib
from gi.repository import GLib
dbus.mainloop.glib.DBusGMainLoop(set_as_default=True)
NAME = "org.freedesktop.Notifications"
bus = dbus.bus.BusConnection(sys.argv[1])
if bus.request_name(NAME, dbus.bus.NAME_FLAG_DO_NOT_QUEUE) != dbus.bus.REQUEST_NAME_REPLY_PRIMARY_OWNER:
    print("refused", flush=True)
    sys.exit(1)
class Server(dbus.service.Object):
    @dbus.service.method(NAME, in_signature="susssasa{sv}i", out_signature="u")
    def Notify(self, app, replaces, icon, summary, body, actions, hints, timeout):
        print(summary, flush=True)
        return 1
Server(bus, "/org/freedesktop/Notifications")
print("has it", flush=True)
GLib.MainLoop().run()
'''

# A display server, made up, for whoever only looks whether there is one: `server.py <socket>`. It has the lock that
# such a one has: an X server its number in a file, a compositor an empty one that it holds. Told to end it leaves none
# of it behind, killed it does.
SERVER = r'''
import fcntl, os, signal, socket, sys
at = sys.argv[1]
folder, name = os.path.split(at)
is_x = name[:1] == "X" and name[1:].isdigit()
lock = os.path.join(os.path.dirname(folder), "." + name + "-lock") if is_x else at + ".lock"
held = open(lock, "w")
if is_x:
    held.write("%10d\n" % os.getpid())
    held.flush()
else:
    fcntl.flock(held, fcntl.LOCK_EX | fcntl.LOCK_NB)
listens = socket.socket(socket.AF_UNIX)
listens.bind(at)
listens.listen(8)
def ends(*_):
    os.unlink(at)
    os.unlink(lock)
    sys.exit(0)
signal.signal(signal.SIGTERM, ends)
print("listens", flush=True)
while True:
    try:
        listens.accept()[0].close()
    except OSError:
        pass
'''

# An X server that nobody uses, as its display manager starts it: `ready.py <server> <its arguments>`. It tells
# whoever started it by a signal that it is ready, and once more each time that it has begun anew. Each is a line here.
READY = r'''
import signal, subprocess, sys, threading
signal.signal(signal.SIGUSR1, lambda *_: print("ready", flush=True))
server = subprocess.Popen(sys.argv[1:], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, preexec_fn=lambda: signal.signal(signal.SIGUSR1, signal.SIG_IGN))
threading.Thread(target=lambda: (sys.stdin.read(), server.terminate()), daemon=True).start()
print("ended", server.wait(), flush=True)
'''

# (LD_PRELOAD, on a host) An X server called `X` is root's: what the kernel would say to this user of it and of its
# socket, here where there is no other user. Its `status` is the file of its number in the folder $ROOTS.
ROOTS = r'''
#define _GNU_SOURCE
#include <dirent.h>
#include <dlfcn.h>
#include <errno.h>
#include <fcntl.h>
#include <stdarg.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <sys/syscall.h>
#include <unistd.h>
static char status[256];
static int is_its(const char *path, const char *what) {
    int pid; char is[32] = "", name[64], called[3] = "";
    if (!path || sscanf(path, "/proc/%d/%31s", &pid, is) != 2 || strcmp(is, what)) return 0;
    snprintf(name, sizeof name, "/proc/%d/comm", pid);
    int comm = syscall(SYS_openat, AT_FDCWD, name, O_RDONLY);
    if (comm < 0) return 0;
    int got = read(comm, called, 2);
    close(comm);
    snprintf(status, sizeof status, "%s/%d", getenv("ROOTS"), pid);
    return got == 2 && !strcmp(called, "X\n");
}
static int opens(const char *path, int flags, int mode) {
    if (is_its(path, "environ")) { errno = EACCES; return -1; }
    return syscall(SYS_openat, AT_FDCWD, is_its(path, "status") ? status : path, flags, mode);
}
int open(const char *path, int flags, ...) { va_list more; va_start(more, flags); int mode = va_arg(more, int); va_end(more); return opens(path, flags, mode); }
int open64(const char *path, int flags, ...) { va_list more; va_start(more, flags); int mode = va_arg(more, int); va_end(more); return opens(path, flags | O_LARGEFILE, mode); }
DIR *opendir(const char *path) {
    if (is_its(path, "fd")) { errno = EACCES; return NULL; }
    return ((DIR *(*)(const char *))dlsym(RTLD_NEXT, "opendir"))(path);
}
int statx(int from, const char *path, int flags, unsigned mask, struct statx *is) {
    char lock[64];
    int done = syscall(SYS_statx, from, path, flags, mask, is);
    if (!done && path && !strncmp(path, "/tmp/.X11-unix/X", 16)) {
        snprintf(lock, sizeof lock, "/tmp/.%s-lock", path + 15);
        if (access(lock, F_OK)) is->stx_uid = 0;
    }
    return done;
}
'''

# A process has its own memory locked from here on, by a page of `NeverWrittenBack`'s. Its number is in the
# runtime folder first, under the page's name.
LOCK = r'''
def lock(page):
    import mmap, os
    with open(os.path.join(os.environ["XDG_RUNTIME_DIR"], os.path.basename(page) + ".locked"), "w") as f:
        f.write(str(os.getpid()))
    first = mmap.mmap(os.open(page, os.O_RDWR), 4096)
    first[0] = 7
    mmap.mmap(os.open(page, os.O_RDONLY), 4096, mmap.MAP_PRIVATE, mmap.PROT_READ)
'''

# A Wayland client whose connection a process made that had its memory locked by then: `locked.py <page>
# <command...>`. Another thread of it connects, with nothing that it would have to ask any memory for.
LOCKED = LOCK + r'''
import ctypes, os, signal, socket, struct, sys, threading, time
made, connect = socket.socket(socket.AF_UNIX), ctypes.CDLL(None).connect
made.set_inheritable(True)
at = struct.pack("H108s", socket.AF_UNIX, os.path.join(os.environ["XDG_RUNTIME_DIR"], os.environ["WAYLAND_DISPLAY"]).encode())
child = os.fork()
if not child:
    while True:
        try:
            made.getpeername()
            break
        except OSError:
            time.sleep(0.001)
    os.execve(sys.argv[2], sys.argv[2:], dict(os.environ, WAYLAND_SOCKET=str(made.fileno())))
stat = os.open("/proc/self/stat", os.O_RDONLY)
def connects(sized):
    while sized and b") D " not in os.pread(stat, 400, 0):
        time.sleep(0.001)
    connect(made.fileno(), at, sized)
connects(0)  # refused: that all it takes is there
threading.Thread(target=connects, args=[len(at)], daemon=True).start()
lock(sys.argv[1])
os.kill(child, signal.SIGKILL)
'''

# A client of the portal's that writes down all it is sent, in order: `asker.py <url> [token [heir]]`. With
# `heir` the process that made the connection ends, and a child of its asks on it. With a page there instead,
# that process goes on with its memory locked.
ASKER = LOCK + r'''
import json, os, sys, time
import dbus, dbus.lowlevel, dbus.mainloop.glib
from gi.repository import GLib
dbus.mainloop.glib.DBusGMainLoop(set_as_default=True)
url, token, heir = (sys.argv[1:] + ["", ""])[:3]
bus, loop, seen, began = dbus.SessionBus(), GLib.MainLoop(), [], time.time()
if heir:
    if os.fork():
        if heir != "heir":
            lock(heir)
        os._exit(0)
    time.sleep(1)
NAME, PATH = "org.freedesktop.portal.Desktop", "/org/freedesktop/portal/desktop"
# Where a caller listens before it asks.
expected = "%s/request/%s/%s" % (PATH, bus.get_unique_name()[1:].replace(".", "_"), token or "t")
def heard(_, m):
    if m.get_member() == "Response":
        seen.append(["response", str(m.get_path()), int(m.get_args_list()[0]), time.time() - began])
        loop.quit()
    return dbus.lowlevel.HANDLER_RESULT_NOT_YET_HANDLED
bus.add_message_filter(heard)
def replied(handle):
    seen.append(["reply", str(handle), time.time() - began])
def refused(e):
    seen.append(["error", e.get_dbus_name(), time.time() - began])
    loop.quit()
bus.call_async(NAME, PATH, "org.freedesktop.portal.OpenURI", "OpenURI", "ssa{sv}",
               ("", url, dbus.Dictionary({"handle_token": token} if token else {}, signature="sv")), replied, refused)
GLib.timeout_add(8000, loop.quit)
loop.run()
print(json.dumps({"seen": seen, "expected": expected}))
'''

# A program that asks the portal for a thread for sound, as PipeWire's do: each call of a JSON list, with
# "process", "thread" and "parent" for its own numbers. How each was answered, and in how many seconds.
SOUNDS = r'''
import json, os, sys, threading, time
import dbus
bus, REALTIME, got = dbus.SessionBus(), "org.freedesktop.portal.Realtime", []
numbers = {"process": os.getpid(), "thread": threading.get_native_id(), "parent": os.getppid()}
def said(value):
    if isinstance(value, dict):
        return {str(k): said(v) for k, v in value.items()}
    return value if value is None else [type(value).__name__, int(value)]
for member, *given in json.loads(sys.argv[1]):
    interface, takes = REALTIME, "ttu" if "Realtime" in member else "tti"
    if member.startswith("Get"):
        interface, given = "org.freedesktop.DBus.Properties", [REALTIME] + given
        takes = "s" * len(given)
    began = time.time()
    try:
        answer = said(bus.call_blocking("org.freedesktop.portal.Desktop", "/org/freedesktop/portal/desktop", interface, member, takes, [numbers.get(g, g) for g in given], timeout=10))
    except dbus.DBusException as e:
        answer = [e.get_dbus_name(), e.get_dbus_message()]
    got.append([answer, round(time.time() - began, 4)])
print(json.dumps({"numbers": numbers, "got": [g[0] for g in got], "seconds": [g[1] for g in got]}))
'''

# Many links asked of the portal at once, on one connection: `crowd.py <how many> <link>`, each with a
# number after it. It says "asked" when each has its reply; and at the end what they were, how each request
# ended, and how many had not when the name changed hands, after which nobody hears of one any more ("left":
# null where all had ended before it did).
CROWD = r'''
import collections, json, sys, time
import dbus, dbus.lowlevel, dbus.mainloop.glib
from gi.repository import GLib
dbus.mainloop.glib.DBusGMainLoop(set_as_default=True)
how_many, link = int(sys.argv[1]), sys.argv[2]
NAME, PATH = "org.freedesktop.portal.Desktop", "/org/freedesktop/portal/desktop"
bus, loop, began = dbus.SessionBus(), GLib.MainLoop(), time.time()
requests, ended, refused, said = set(), {}, collections.Counter(), {"replied": None, "left": None}
def look():
    if said["replied"] is None and len(requests) + sum(refused.values()) == how_many:
        said["replied"] = round(time.time() - began, 3)
        print("asked", flush=True)
    if said["replied"] is not None and requests <= set(ended):
        loop.quit()
def heard(_, m):
    if m.get_member() == "Response":
        ended[str(m.get_path())] = int(m.get_args_list()[0])
        look()
    return dbus.lowlevel.HANDLER_RESULT_NOT_YET_HANDLED
def owner(name, was, now):
    if was and said["left"] is None:
        said["left"] = len(requests - set(ended))
        loop.quit()
def opened(handle):
    requests.add(str(handle))
    look()
def error(e):
    refused[e.get_dbus_name().rpartition(".")[2]] += 1
    look()
bus.add_message_filter(heard)
bus.add_signal_receiver(owner, "NameOwnerChanged", "org.freedesktop.DBus", arg0=NAME)
for n in range(how_many):
    bus.call_async(NAME, PATH, "org.freedesktop.portal.OpenURI", "OpenURI", "ssa{sv}", ("", "%s&n=%d" % (link, n), dbus.Dictionary({"handle_token": "n%d" % n}, signature="sv")), opened, error)
GLib.timeout_add(40000, loop.quit)
loop.run()
print(json.dumps(dict(said, requests=len(requests), refused=refused, ended=collections.Counter(ended.values()), waiting=len(requests - set(ended)))))
'''

# What a program has that speaks to the bus straight on its socket, and so says what no library would.
STRAIGHT = r'''
import json, os, socket, struct, sys, time
from gi.repository import Gio, GLib
NAME, PATH, CAN = "org.freedesktop.portal.Desktop", "/org/freedesktop/portal/desktop", Gio.DBusCapabilityFlags.UNIX_FD_PASSING
bus = socket.socket(socket.AF_UNIX)
bus.connect(os.environ["DBUS_SESSION_BUS_ADDRESS"].partition("path=")[2])
bus.sendall(b"\0AUTH EXTERNAL " + str(os.getuid()).encode().hex().encode() + b"\r\n")
assert bus.recv(1000).startswith(b"OK")
bus.sendall(b"NEGOTIATE_UNIX_FD\r\n")
assert bus.recv(1000).startswith(b"AGREE")
bus.sendall(b"BEGIN\r\n")
serial, had = 0, b""
def message(m, body=None):
    global serial
    serial += 1
    m.set_serial(serial)
    if body is not None:
        m.set_body(body)
    return bytes(m.to_blob(CAN))
def heard():
    """The answer to what was sent last."""
    global had
    while True:
        while len(had) < 16 or len(had) < Gio.DBusMessage.bytes_needed(had[:16]):
            part = bus.recv(1 << 16)
            assert part, "the bus hung up"
            had += part
        size = Gio.DBusMessage.bytes_needed(had[:16])
        m, had = Gio.DBusMessage.new_from_blob(had[:size], CAN), had[size:]
        if m.get_reply_serial() == serial:
            return m
def ask(name, path, interface, member, body=None):
    bus.sendall(message(Gio.DBusMessage.new_method_call(name, path, interface, member), body))
    return heard()
BUS = ("org.freedesktop.DBus", "/org/freedesktop/DBus", "org.freedesktop.DBus")
ask(*BUS, "Hello")
def owner():
    return ask(*BUS, "GetNameOwner", GLib.Variant("(s)", (NAME,))).get_body().unpack()[0]
'''

# One that answers in the bus's place: `forger.py <link> <process>`. It asks the portal for the link, and
# in the same breath sends the host the answer to what the host is about to ask the bus: that it is this
# process that asks. The host numbers its questions one after the other, and its last answer says where it
# is. All of it is with the bus before the host has asked.
FORGER = STRAIGHT + r'''
link, victim, host = sys.argv[1], int(sys.argv[2]), owner()
last = ask(NAME, PATH, "org.freedesktop.DBus.Peer", "Ping").get_serial()
breath = message(Gio.DBusMessage.new_method_call(NAME, PATH, "org.freedesktop.portal.OpenURI", "OpenURI"), GLib.Variant("(ssa{sv})", ("", link, {})))
for number in range(last + 1, last + 40):
    for says in (GLib.Variant("(u)", (victim,)), GLib.Variant("(a{sv})", ({"ProcessID": GLib.Variant("u", victim)},))):
        forged = Gio.DBusMessage()
        forged.set_message_type(Gio.DBusMessageType.METHOD_RETURN)
        forged.set_flags(Gio.DBusMessageFlags.NO_REPLY_EXPECTED)
        forged.set_destination(host)
        forged.set_reply_serial(number)
        breath += message(forged, says)
bus.sendall(breath)
bus.settimeout(1)  # and until all of it is read
try:
    while bus.recv(1 << 16):
        pass
except socket.timeout:
    pass
'''

# One that asks for next to nothing over and over, for so long: `pings.py <seconds> [every]`. How long it waits
# each time. With `every`, whenever so many seconds have passed by the clock, and up to a millisecond more: at
# about the same moments as whoever else is told so.
PINGS = STRAIGHT + r'''
waits, until, every = [], time.time() + float(sys.argv[1]), float((sys.argv[2:] + ["0"])[0])
while time.time() < until:
    if every:
        time.sleep(every - time.time() % every + os.urandom(1)[0] / 256000)
    began = time.time()
    ask(NAME, PATH, "org.freedesktop.DBus.Peer", "Ping")
    waits.append(round(time.time() - began, 4))
    time.sleep(0.005)
print(json.dumps(waits))
'''

# One that sends calls as long as a bus takes any, to the byte and a little less: it writes the sender's
# name into each, and so hands on longer ones than anybody may send. What each is answered with.
LONGEST = STRAIGHT + r'''
got, before = [], owner()
bus.settimeout(60)
for less in (0, 8, 16, 24):
    m = message(Gio.DBusMessage.new_method_call(NAME, PATH, "org.freedesktop.portal.OpenURI", "OpenURI"), GLib.Variant("(s)", ("",)))
    # A string and nothing else: how long it is, itself, and its end. The message's own length says how long
    # what follows the header is.
    head = m[:len(m) - 5]
    string = (1 << 27) - less - len(head) - 5
    began = time.time()
    bus.sendall(head[:4] + struct.pack("<I", string + 5) + head[8:] + struct.pack("<I", string))
    piece = b"a" * (1 << 20)
    for at in range(0, string, len(piece)):
        bus.sendall(piece[:string - at])
    bus.sendall(b"\0")
    got.append([less, (heard().get_error_name() or "").rpartition(".")[2], round(time.time() - began, 2)])
print(json.dumps({"got": got, "same": owner() == before}))
'''

# One that asks for as much as there is to be had, over and over, and reads none of it. It says when it begins, and
# stays: also where nobody takes any more of it.
UNREAD = STRAIGHT + r'''
ask_it = Gio.DBusMessage.new_method_call(NAME, PATH, "org.freedesktop.DBus.Introspectable", "Introspect")
print("asks", flush=True)
while True:
    bus.sendall(b"".join(message(ask_it) for _ in range(100)))
    time.sleep(0.01)
'''

# Some who ask the host itself for more than anybody has to: `flood.py <socket> <seconds> <how many> <what>`. Each
# says that over and over and reads no answer (`silent`: it says nothing), and comes again when it is hung up on. Or
# (`brief ...`) it says it once, reads an answer, goes, and comes again.
FLOOD = r'''
import select, socket, sys, threading, time
at, until, what = sys.argv[1], time.time() + float(sys.argv[2]), sys.argv[4].encode().decode("unicode_escape").replace("MUCH", "a" * 200000).encode()
def one():
    while time.time() < until:
        s, over = socket.socket(socket.AF_UNIX), select.poll()
        s.setsockopt(socket.SOL_SOCKET, socket.SO_RCVBUF, 1024)
        s.settimeout(0.5)
        try:
            s.connect(at)
            if what.startswith(b"brief "):
                s.sendall(what[6:])
                s.recv(1000)
                s.close()
                continue
            while what != b"silent" and time.time() < until:
                s.sendall(what * (1 + 10000 // len(what)))
        except OSError:
            pass
        over.register(s, 0)
        while time.time() < until and not over.poll(100):
            pass
        s.close()
for _ in range(int(sys.argv[3])):
    threading.Thread(target=one).start()
'''

# One that hands over, with calls, what takes an hour to close: `hands.py <calls> <what>`. As many with each as
# the bus lets: sockets that linger, whose other end nobody reads (`plain`); others that have one of those in
# their queue, where nobody can turn that off (`inside`); or the first, of which it keeps its own (`kept`). What
# each call is answered with and how soon, and how soon the next. Then it waits, as those end when it ends.
HANDS = STRAIGHT + r'''
import array
calls, what, ends, got = int(sys.argv[1]), sys.argv[2], [], []
def lingers():
    at, one = socket.socket(), socket.socket()
    at.setsockopt(socket.SOL_SOCKET, socket.SO_RCVBUF, 4096)
    one.setsockopt(socket.SOL_SOCKET, socket.SO_SNDBUF, 4096)
    at.bind(("127.0.0.1", 0))
    at.listen(1)
    one.connect(at.getsockname())
    ends.append(at.accept()[0])
    one.setsockopt(socket.SOL_SOCKET, socket.SO_LINGER, struct.pack("ii", 1, 3600))
    one.setblocking(False)
    try:
        while True:
            one.send(b"x" * 4096)
    except BlockingIOError:
        return one
def inside():
    one, other = socket.socketpair()
    given = lingers()
    other.sendmsg([b"?"], [(socket.SOL_SOCKET, socket.SCM_RIGHTS, array.array("i", [given.fileno()]))])
    return one
for _ in range(calls):
    given = [inside() if what == "inside" else lingers() for _ in range(16)]
    m = Gio.DBusMessage.new_method_call(NAME, PATH, "org.freedesktop.portal.OpenURI", "OpenFile")
    # Only so that the message says how many there are.
    m.set_unix_fd_list(Gio.UnixFDList.new_from_array([os.open("/dev/null", os.O_RDONLY) for _ in given]))
    began = time.time()
    bus.sendmsg([message(m, GLib.Variant("(sha{sv})", ("", 0, {})))], [(socket.SOL_SOCKET, socket.SCM_RIGHTS, array.array("i", [one.fileno() for one in given]))])
    if what == "kept":
        ends += given
    del given
    answer, answered = (heard().get_error_name() or "").rpartition(".")[2], time.time()
    ask(NAME, PATH, "org.freedesktop.DBus.Peer", "Ping")
    got.append([answer, round(answered - began, 2), round(time.time() - answered, 2)])
print(json.dumps(got), flush=True)
time.sleep(600)
'''

# One that says more than anybody has to say: what each of it is answered with, and how soon.
LONG = r'''
import json, sys, time
import dbus, dbus.lowlevel
NAME, PATH = "org.freedesktop.portal.Desktop", "/org/freedesktop/portal/desktop"
PROPERTIES, OPEN = "org.freedesktop.DBus.Properties", "org.freedesktop.portal.OpenURI"
bus, link, got = dbus.SessionBus(), sys.argv[1], {}
# Of 28 MiB; and an error's text shows each of these letters as five. (No longer path comes through a bus
# that has to ask AppArmor about it.)
long, none = "\x01" * (28 << 20), dbus.Dictionary({}, signature="sv")
for what, path, interface, member, signature, given in [
    ("a property's name", PATH, PROPERTIES, "Get", "ss", (OPEN, long)),
    ("an interface's", PATH, PROPERTIES, "GetAll", "s", (long,)),
    ("one of 60000", PATH, PROPERTIES, "GetAll", "s", (long[:60000],)),
    ("a link", PATH, OPEN, "OpenURI", "ssa{sv}", ("", link + "a" * len(long), none)),
    ("a link of 200000", PATH, OPEN, "OpenURI", "ssa{sv}", ("", link + "a" * 200000, none)),
    ("a token", PATH, OPEN, "OpenURI", "ssa{sv}", ("", link, dbus.Dictionary({"handle_token": "t" * 60000}, signature="sv"))),
    ("an option", PATH, OPEN, "OpenURI", "ssa{sv}", ("", link, dbus.Dictionary({"else": long}, signature="sv"))),
    ("an object's path", "/" + "a" * 3000, OPEN, "OpenURI", "ssa{sv}", ("", link, none)),
]:
    m, began = dbus.lowlevel.MethodCallMessage(NAME, path, interface, member), time.time()
    m.append(*given, signature=signature)
    try:
        bus.send_message_with_reply_and_block(m, 5)
        answer = None, ""
    except dbus.DBusException as e:
        answer = e.get_dbus_name().rpartition(".")[2], str(e)[:300]
    got[what] = [round(time.time() - began, 2), *answer]
print(json.dumps(got))
'''


class Through:
    """Another way to a bus, which can be cut: what comes on one side goes out on the other, with the
    descriptors that came with it."""

    def __init__(self, path, to):
        self.address, self.to, self.ways = "unix:path=" + path, to, []
        self.listener = socket.socket(socket.AF_UNIX)
        self.listener.bind(path)
        self.listener.listen(8)
        threading.Thread(target=self.accept, daemon=True).start()

    def accept(self):
        while True:
            near, far = self.listener.accept()[0], socket.socket(socket.AF_UNIX)
            far.connect(self.to)
            self.ways.append((near, far))
            for one, other in ((near, far), (far, near)):
                threading.Thread(target=self.carry, args=(one, other), daemon=True).start()

    def carry(self, one, other):
        try:
            while True:
                data, descriptors, _, _ = socket.recv_fds(one, 1 << 16, 16)
                if not data:
                    break
                if descriptors:
                    data = data[socket.send_fds(other, [data], descriptors):]
                for descriptor in descriptors:
                    os.close(descriptor)
                other.sendall(data)
        except OSError:
            pass
        self.close(one, other)

    def close(self, *ends):
        for end in ends:
            try:
                end.shutdown(socket.SHUT_RDWR)
            except OSError:
                pass

    def cut(self):
        """End every connection made so far, as a bus that throws somebody out does."""
        ways, self.ways = self.ways, []
        for ends in ways:
            self.close(*ends)


class Buses:
    """A session bus and a system bus for one host, in its runtime folder, with nobody on them but who
    the rig puts there: never this machine's own. `theirs`: the session bus has a desktop's portal it
    can start. `also`: another place the session bus listens, for who cannot see that folder. What anybody
    may do on it is what the real one lets them (its session.conf); but for `unread`, how many bytes of what a
    program has sent may lie there unread before the bus reads no more from it."""

    CONFIG = """<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN" "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<busconfig>
  <type>session</type>
  %s
  <policy context="default"><allow send_destination="*" eavesdrop="true"/><allow eavesdrop="true"/><allow own="*"/></policy>
  <limit name="max_incoming_bytes">%d</limit>
  <limit name="max_outgoing_bytes">1000000000</limit>
  <limit name="max_message_size">1000000000</limit>
  <limit name="max_replies_per_connection">50000</limit>
</busconfig>
"""

    def __init__(self, rig, runtime, theirs=True, also=None, there=True, unread=1000000000):
        """`there`: whether the session bus is, from the beginning ([`Buses.start`])."""
        self.rig = rig
        self.runtime = runtime
        self.procs = {}
        services = os.path.join(rig.work, "services-" + os.path.basename(runtime))
        self.session, self.system = ("unix:path=%s/%s" % (runtime, name) for name in ("bus", "system-bus"))
        self.theirs = [rig.xdg_desktop_portal, "-I", os.path.join(rig.work, "theirs.py"), self.session, rig.records]
        os.makedirs(services)
        if theirs:
            write(os.path.join(services, PORTAL + ".service"), "[D-BUS Service]\nName=%s\nExec=%s\n" % (PORTAL, " ".join(self.theirs)))
        os.makedirs(runtime, mode=0o700, exist_ok=True)
        for name, more in (("bus", "<servicedir>%s</servicedir>" % services), ("system-bus", "")):
            path = os.path.join(runtime, name)
            listens = "".join("<listen>unix:path=%s</listen>" % one for one in (path, also if name == "bus" else None) if one)
            write(path + ".conf", self.CONFIG % (listens + more, unread))
        self.says = self.bus = None
        self.start("system-bus")
        if there:
            self.start("bus")

    def start(self, name):
        path = os.path.join(self.runtime, name)
        self.procs[name] = subprocess.Popen(["dbus-daemon", "--nofork", "--nopidfile", "--config-file=" + path + ".conf"],
                                            env=self.rig.base_env(os.path.join(self.rig.work, "bus-home"), self.runtime), stderr=open(os.path.join(self.rig.work, "bus.log"), "a"))
        for _ in range(100):
            if os.path.exists(path):
                break
            time.sleep(0.05)
        else:
            raise SystemExit("no bus at " + path)
        if name == "bus":
            self.bus = dbus.bus.BusConnection(self.session)

    def env(self):
        return {"DBUS_SESSION_BUS_ADDRESS": self.session, "DBUS_SYSTEM_BUS_ADDRESS": self.system}

    def say(self, **what):
        """Have logind and the user manager, which are there from the first word, say this from now on."""
        if self.says is None:
            self.says = subprocess.Popen([sys.executable, "-I", os.path.join(self.rig.work, "says.py"), self.session, self.system],
                                         stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=open(os.path.join(self.rig.work, "says.log"), "a"), text=True)
            assert self.says.stdout.readline() == "{}\n", "the made-up logind and user manager did not start"
        self.says.stdin.write(json.dumps(what) + "\n")
        self.says.stdin.flush()
        return json.loads(self.says.stdout.readline())

    def owner(self, of=PORTAL):
        """The process that has the portal's name, or another, or None. The bus says; whoever has it is not asked."""
        ask = lambda what, name: self.bus.call_blocking("org.freedesktop.DBus", "/org/freedesktop/DBus", "org.freedesktop.DBus", what, "s", (name,))
        try:
            return int(ask("GetConnectionUnixProcessID", ask("GetNameOwner", of)))
        except dbus.DBusException:
            return None

    def until_owned_by(self, pid, seconds=5, of=PORTAL):
        """How long until `pid` has the name (None: nobody), or None if it never does."""
        began = time.time()
        while time.time() - began < seconds:
            if self.owner(of) == pid:
                return round(time.time() - began, 3)
            time.sleep(0.005)
        return None

    def stop(self):
        for proc in [self.says] + list(self.procs.values()):
            if proc is not None:
                proc.send_signal(signal.SIGCONT)
                self.rig.stop(proc, wait=5)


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
        self.device = Agent(run, "device")
        self.relay = Relay(run, "a")
        self.run_folder = run
        self.made_up_browser = os.path.join(work, "bin", "madeup-browser")
        # It ends at once, as a second start of a browser does, but for one address it stays open. A page
        # with an address to write to has it ask the portal for that in its turn.
        write(self.made_up_browser, RECORDER % ("browser", self.records,
              'if any("stays-open" in arg for arg in sys.argv[1:]):\n    time.sleep(30)\n'
              'if sys.argv[1:] and "/write-to-us?" in sys.argv[1]:\n'
              '    os.execv("/bin/sh", ["sh", "-c", \'exec "$@" > "$0"\', os.path.join(folder, "written"), sys.executable, "-I", %r, "mailto:us@example.com?from=page"])\n'
              % os.path.join(work, "asker.py")), 0o755)
        # The host's own opener: after writing down, an address of the web goes on to the system's
        # xdg-open, which opens the made-up browser; anything else stops here, and one it is to fail at.
        # The desktop it would look for is named (DE), being none: it asks a session bus for it, which is
        # not there, dbus-launch starts one, and of two at once the second stands still for three seconds.
        self.real_bin = os.path.join(work, "realbin")
        write(os.path.join(self.real_bin, "xdg-open"), RECORDER % ("host", self.records,
              'if sys.argv[1:] and "/loop?" in sys.argv[1]:\n'  # one that asks the portal in its turn
              '    os.execv(sys.executable, [sys.executable, "-I", %r, sys.argv[1]])\n'
              'if any("opener-fails" in arg for arg in sys.argv[1:]):\n    sys.exit(4)\n'
              'if sys.argv[1:] and sys.argv[1].startswith(("http://", "https://")):\n'
              '    os.execve("/usr/bin/xdg-open", ["xdg-open"] + sys.argv[1:], dict(os.environ, DE="generic"))\n'
              'if any("stays-open" in arg for arg in sys.argv[1:]):\n    time.sleep(30)\n' % os.path.join(work, "asker.py")), 0o755)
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
        for name, text in (("says.py", SAYS), ("theirs.py", THEIRS), ("asker.py", ASKER), ("locked.py", LOCKED), ("sounds.py", SOUNDS),
                           ("crowd.py", CROWD), ("forger.py", FORGER), ("long.py", LONG), ("longest.py", LONGEST), ("hands.py", HANDS), ("unread.py", UNREAD), ("flood.py", FLOOD), ("pings.py", PINGS), ("server.py", SERVER), ("notified.py", NOTIFIED), ("ready.py", READY)):
            write(os.path.join(work, name), text)
        # What a desktop's portal is started as. The host goes by that.
        self.xdg_desktop_portal = os.path.join(work, "libexec", "xdg-desktop-portal")
        os.makedirs(os.path.dirname(self.xdg_desktop_portal))
        os.symlink(sys.executable, self.xdg_desktop_portal)
        # What a stranger would have the host run for the computer's opener.
        self.forged_bin = os.path.join(work, "forged-bin")
        write(os.path.join(self.forged_bin, "xdg-open"), RECORDER % ("forged", self.records, ""), 0o755)
        # Nobody logged in but over ssh, as a host in a cupboard is.
        self.buses = Buses(self, "/run/user/%d" % self.uid, also=os.path.join(run, "session-bus"))
        self.buses.say(session="52", rtkit="grants")
        self.host_env.update(self.buses.env())
        self.others = 0
        self.host_fp = self.fingerprint(self.host_env)
        apps = []
        for app, extra in (("linker", ""), ("keeper", 'env = [["SPATIAND_LINKS", "here"]]\n'),
                           ("bare", 'env = [["PATH", "/nowhere"], ["BROWSER", ""]]\n'),
                           ("plain", 'env = [["XDG_CONFIG_HOME", "%s"]]\n' % os.path.join(work, "plain-config")),
                           ("own", 'env = [["XDG_CONFIG_HOME", "%s"]]\n' % os.path.join(work, "own-config"))):
            apps.append('[[app]]\nid = "%s"\nname = "%s"\nexec = "%s"\nargs = ["-I", "%s", "%s"]\n%s' % (
                app, app.title(), sys.executable, os.path.join(work, "app.py"), os.path.join(work, app), extra))
        apps.append('[[app]]\nid = "launched"\nname = "Launched"\nexec = "/bin/sh"\nargs = ["-c", "%s -I %s %s &"]\n' % (
            sys.executable, os.path.join(work, "app.py"), os.path.join(work, "launched")))
        # As `flatpak run` leaves one: its bus proxy, which has what the host told it and has left its
        # parents, and the process the host started, which has nothing of it.
        one = "%s -I %s %s" % (sys.executable, os.path.join(work, "app.py"), os.path.join(work, "boxed"))
        apps.append('[[app]]\nid = "boxed"\nname = "Boxed"\nexec = "/bin/sh"\nargs = ["-c", "setsid -f %s-proxy; exec env -i %s"]\n' % (one, one))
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
            "SPATIAND_ASSIST_KEY", "SPATIAND_CHROMIUM", "SPATIAND_LINKS", "SPATIAND_PORTAL", "SPATIAND_WINDOW") and not k.startswith("SPATIAND_LINKS_")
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

    def other_host(self, name, buses, more=None, log=None, memory=4 << 30):
        """Another host, on buses of its own: one told otherwise, or on another kind of computer. It ends where
        it wants more memory than that."""
        env = self.base_env(os.path.join(self.work, "other-" + name), buses.runtime)
        env.update({k: self.host_env[k] for k in ("PATH", "XDG_DATA_DIRS")})
        env.update(buses.env())
        env.update(more or {})
        log = log or os.path.join(self.work, "other-%s.log" % name)
        self.others += 1
        host = subprocess.Popen([shutil.which("prlimit"), "--data=%d" % memory, self.programs["spatiand-host"], "--port", str(PORT + 10 * self.others)], env=env,
                                stdout=open(log, "a"), stderr=subprocess.STDOUT)
        self.procs.append(host)
        self.wait_log(log, "portal: links asked of the desktop portal here are", 40, "word of the portal from the host " + name)
        return host, log

    def serve(self, at, env):
        """A display server, which listens at `at` when this returns."""
        server = subprocess.Popen([sys.executable, "-I", os.path.join(self.work, "server.py"), at], env=env, stdout=subprocess.PIPE, text=True)
        self.procs.append(server)
        assert server.stdout.readline() == "listens\n", "no display server at " + at
        return server

    def ask(self, line, wait=8, control=None):
        s = socket.socket(socket.AF_UNIX)
        s.connect(control or self.control)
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
        ready = [os.path.join(self.work, one, "ready") for one in ([app, app + "-proxy"] if app == "boxed" else [app])]
        for _ in range(100):
            if all(map(os.path.exists, ready)):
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
        until = time.time() + timeout
        while True:
            try:
                f = os.open(os.path.join(self.work, app, "in"), os.O_WRONLY | os.O_NONBLOCK)
                break
            except OSError as e:  # nobody has it open to read: it is between two of these, or has ended
                if e.errno != errno.ENXIO or time.time() > until:
                    return {"rc": None, "seconds": timeout, "stderr": "%s takes nothing: %s" % (app, e)}
                time.sleep(0.02)
        os.write(f, (json.dumps({"case": case, "argv": argv, "env": env or {}, "background": background}) + "\n").encode())
        os.close(f)
        answer = os.path.join(self.work, app, "done-%s.json" % case)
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

    def has_left(self, what, mark):
        """Until a session has ended, and the host's main loop knows of it. The network's thread says it first, and
        that loop may still have settings to write that the session brought: here, where the host's home is on a
        share, it was three seconds late once, and sent a link to the one that had gone."""
        self.wait_log(self.host_log, " left", 40, what, mark)
        for _ in range(2):
            self.ask("running")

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
    if dbus is None or not all(shutil.which(program) for program in ("dbus-daemon", "gdbus", "gio")):
        raise SystemExit("the host side's buses need dbus-daemon, gdbus, gio, and python3's dbus and gi")
    at_rest(work)
    rig = Rig(work, run, programs)
    results = []
    opener = os.path.realpath(programs["spatiand-host-open"])
    # The opener as the host names it: beside its own program, as that really is.
    named = os.path.join(os.path.dirname(os.path.realpath(programs["spatiand-host"])), "spatiand-host-open")
    window_client = [sys.executable, "-I", os.path.join(HERE, "window-menu-e2e.py"), "--client"]
    asker = [sys.executable, "-I", os.path.join(work, "asker.py")]
    sounds = lambda *calls: [sys.executable, "-I", os.path.join(work, "sounds.py"), json.dumps(calls)]
    own, ahead = ["MakeThreadRealtimeWithPID", "process", "thread", 20], ["MakeThreadHighPriorityWithPID", "process", 0, -11]
    crowd = lambda how_many, link: [sys.executable, "-I", os.path.join(work, "crowd.py"), str(how_many), link]
    # The system's xdg-open asks the portal, as the one inside a Flatpak does, where it finds this file
    # in the runtime folder: its own switch.
    flatpak = {"XDG_RUNTIME_DIR": "/run/user/%d/flatpak" % rig.uid}
    os.makedirs(flatpak["XDG_RUNTIME_DIR"], mode=0o700)
    write(os.path.join(flatpak["XDG_RUNTIME_DIR"], "flatpak-info"), "")

    def gdbus(method, *args, path=PORTAL_PATH):
        return ["/usr/bin/gdbus", "call", "--session", "--dest", PORTAL, "--object-path", path, "--method", method, *args]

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

    def ended_with(done_, code):
        """What `asker` wrote down: its request's object, where it listened, and then the end of it."""
        try:
            said = json.loads(done_.get("stdout") or "null") or {"seen": []}
        except ValueError:
            return False
        seen = said["seen"]
        return [s[0] for s in seen] == ["reply", "response"] and seen[0][1] == seen[1][1] == said["expected"] and seen[1][2] == code

    def stays(name, link, argv=None, app="linker", env=None, browser=True, by_portal=False):
        """A link kept on the host: the host's opener got it as it was asked, once, the device not.
        `by_portal`: asked of the portal, whose `Response` says that it opened."""
        done_ = rig.run(app, name, argv or (asker + [link] if by_portal else ["xdg-open", link]), env=env)
        settle()
        host = rig.with_url("host", link)
        device = rig.with_url("device", link)
        browsed = rig.with_url("browser", link)
        ok = done_["rc"] == 0 and len(host) == 1 and host[0]["argv"] == [link] and not device
        if browser:
            ok = ok and len(browsed) == 1
        if by_portal:
            ok = ok and ended_with(done_, 0)
        check(name, ok, {"done": done_, "host": host, "device": device, "browser": browsed})
        return host

    def crosses(name, link, argv=None, env=None, app="linker", by_portal=False):
        done_ = rig.run(app, name, argv or (asker + [link, "mine_1"] if by_portal else ["xdg-open", link]), env=env)
        settle()
        device = rig.with_url("device", link)
        host = rig.with_url("host", link)
        browsed = rig.with_url("browser", link)
        check(name, done_["rc"] == 0 and len(device) == 1 and not host and not browsed and (not by_portal or ended_with(done_, 0)),
              {"done": done_, "device": device, "host": host, "browser": browsed})

    # Where a link was opened: on the host, by its opener and in its browser; or on the device.
    on_the_host, on_the_device = {"host": 1, "browser": 1, "device": 0}, {"host": 0, "browser": 0, "device": 1}
    in_no_place = dict.fromkeys(on_the_host, 0)

    def silent_sign_in(case):
        return "https://login.example.com/authorize?code=%s&case=%s&redirect_uri=http://localhost:%d/cb" % (SECRET, case, SILENT)

    def places(link):
        return {kind: len(rig.with_url(kind, link)) for kind in on_the_host}

    def nowhere(name, link, app="linker", env=None, passes=0):
        """A link asked of the portal and opened nowhere, which it says. `passes`: how often the host's
        own opener was given it even so."""
        done_ = rig.run(app, name, asker + [link], env=env)
        settle(1.5)
        opened = {kind: rig.with_url(kind, link) for kind in ("device", "browser", "theirs")}
        host = rig.with_url("host", link)
        check(name, ended_with(done_, 2) and len(host) == passes and not any(opened.values()), {"done": done_, "host": host, "opened": opened})

    def by_address(link):
        """How often the host's own opener was given each address that begins so."""
        return collections.Counter(r["argv"][0] for r in rig.seen("host") if r["argv"] and r["argv"][0].startswith(link))

    def of_a_crowd(text):
        """What `crowd` said at its end, or None where it has not ended."""
        last = (text.splitlines() or [""])[-1]
        return json.loads(last) if last.startswith("{") else None

    def in_background(app, name, argv):
        """Have `app` start this and go on: the file with what it says."""
        out = os.path.join(work, name + ".said")
        write(out, "")
        rig.run(app, name, ["sh", "-c", 'exec "$@" > "$0"', out] + argv, background=True)
        return out

    def strangers_env(name="stranger", buses=None, runtime=None):
        """What a program has that this account runs here, and no host started."""
        return dict(rig.base_env(os.path.join(work, name), runtime or "/run/user/%d" % rig.uid), **(buses or rig.buses).env())

    def by_the_hosts_own(link):
        """Opened by the host's own opener, once, in the host's own environment and nobody else's; and
        neither on the device nor by an opener that somebody brought."""
        records = rig.with_url("host", link)
        return (len(records) == 1 and records[0]["app"] is None and records[0]["preload"] is None and records[0]["path"] == rig.host_env["PATH"]
                and not rig.with_url("device", link) and not rig.seen("forged"))

    def first(said_):
        """The error, or the type, that each call of `sounds` was answered with; None: with nothing."""
        return [got and got[0] for got in said_["got"]]

    def sound_said(stdout):
        """What `sounds` wrote down."""
        try:
            return json.loads(stdout)
        except ValueError:
            return {"numbers": {}, "got": [], "seconds": [], "said": stdout}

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

    def with_no_session():
        """The portal's cases that need no device: whose the name is, and what is asked of it with
        nobody attached. The host has the name when they end."""
        buses, me = rig.buses, rig.host.pid
        answers = "portal: links asked of the desktop portal here are answered by this host"

        def said(words, after):
            return words in open(rig.host_log, errors="replace").read()[after:]

        def unanswered(argv):
            done_ = rig.run("linker", "unanswered", argv)
            return done_, done_["stderr"].partition("GDBus.Error:")[2].partition(": ")[0]

        def ours_again():
            return buses.until_owned_by(me)

        rig.launch("boxed")
        rig.launch("bare")
        took = ours_again()
        check("nobody has the portal's name and no desktop is logged in -> the host has it, and the bus's own portal was not started",
              took is not None and said(answers, 0) and not rig.seen("theirs"), took)
        row = "  links asked of the desktop portal:  "
        checked = lambda **other: [l[len(row):] for l in subprocess.run([programs["spatiand-host"], "--check"], env={**rig.host_env, **other}, capture_output=True, text=True).stdout.splitlines() if l.startswith(row)]
        said_ = checked()
        check("... and `--check` says so", said_ == ["yes"] and buses.owner() == me, said_)
        said_ = checked(SPATIAND_RENDER_NODE="/dev/dri/none")
        check("... and, where no GPU can show an application, that a host there would send no links", said_ == ["no -- this host shows no applications, so it sends no links"], said_)

        link = url("portal-no-session")
        records = stays("asked of the portal, no session attached -> the host's own opener, and a Response that it opened", link, by_portal=True)
        check("... in the environment the application was started with, for that application",
              records and records[0]["app"] == "linker" and records[0]["turn"] == "1" and records[0]["browser"] == rig.made_up_browser
              and bin_ not in records[0]["path"] and records[0]["socket"] is None, records)

        # Everything else asked of the name, answered at once.
        settings = gdbus("org.freedesktop.portal.Settings.Read", "org.freedesktop.appearance", "color-scheme")
        got = {}
        for what, argv, error in [
            ("another interface", settings, "UnknownMethod"),
            ("a file chooser", gdbus("org.freedesktop.portal.FileChooser.OpenFile", "", "a title", "@a{sv} {}"), "UnknownMethod"),
            ("an unknown method", gdbus("org.freedesktop.portal.OpenURI.OpenAnything", "x"), "UnknownMethod"),
            ("an unknown property", gdbus("org.freedesktop.DBus.Properties.Get", "org.freedesktop.portal.OpenURI", "colour"), "InvalidArgs"),
            ("an unknown object", gdbus("org.freedesktop.portal.OpenURI.OpenURI", "", "https://example.com/", "@a{sv} {}", path="/elsewhere"), "UnknownMethod"),
        ]:
            done_, name = unanswered(argv)
            got[what] = (done_["rc"], name, round(done_["seconds"], 2), name == "org.freedesktop.DBus.Error." + error and done_["seconds"] < 1)
        check("what the host does not answer gets the standard error within a second", all(g[3] for g in got.values()), got)
        path = os.path.join(work, "a file of mine.txt")
        write(path, "hello\n")
        done_ = rig.run("linker", "a file", ["/usr/bin/xdg-open", path], env=flatpak)
        check("... a file, asked for as a Flatpak's xdg-open does, by its descriptor", done_["rc"] == 4 and done_["seconds"] < 2, done_)
        done_ = rig.run("linker", "version", gdbus("org.freedesktop.DBus.Properties.Get", "org.freedesktop.portal.OpenURI", "version"))
        check("the version it says is the one with OpenURI and no more", done_["stdout"].strip() == "(<uint32 1>,)", done_)

        # A thread for sound, asked of whoever has the name: RTKit's word, by way of the host.
        def sound(*calls):
            """What came back to a program that made these calls, and what RTKit heard meanwhile."""
            buses.say()
            return sound_said(rig.run("linker", "sound", sounds(*calls))["stdout"]), buses.say()

        said_, heard = sound(own, ahead)
        n = said_["numbers"]
        check("a program asks for a real-time thread of its own, and for one ahead of others -> RTKit hears its numbers, from the host, and its yes goes back",
              said_["got"] == [None, None] and [[t[k] for k in ("call", "process", "thread", "priority", "by")] for t in heard["threads"]]
              == [["realtime", n["process"], n["thread"], 20, me], ["high priority", n["process"], 0, -11, me]], (said_, heard))
        has = {"MaxRealtimePriority": ["Int32", 20], "MinNiceLevel": ["Int32", -15], "RTTimeUSecMax": ["Int64", 200000], "version": ["UInt32", 1]}
        said_, _ = sound(*[["Get", one] for one in has], ["GetAll"])
        check("RTKit's limits asked of the portal, one by one and all at once -> as RTKit has them, with the portal's own version", said_["got"] == [*has.values(), has], said_)
        said_, _ = sound(*[["Get", "version"]] * 100)
        print("      (a call is answered in %.1f ms, the slowest of a hundred in %.1f ms: each has the host look for a desktop first)"
              % (sorted(said_["seconds"])[50] * 1000, max(said_["seconds"]) * 1000), flush=True)
        # The second calls while the host looks for the first, and nobody else says anything until they call again.
        two = [subprocess.Popen([sys.executable, "-I", os.path.join(work, "pings.py"), "6", "0.15"], env=strangers_env("pings"), stdout=subprocess.PIPE, text=True) for _ in range(2)]
        waits = [json.loads(one.communicate(timeout=60)[0]) for one in two]
        check("two who call at the same moment, again and again, and nobody else -> each is answered at once", all(len(each) > 20 and max(each) < 0.1 for each in waits), waits)
        buses.say(rtkit="refuses")
        said_, heard = sound(own, ahead)
        check("RTKit refuses -> its own refusal goes back, as it is",
              said_["got"] == [["org.freedesktop.DBus.Error.AccessDenied", "Operation not permitted"]] * 2 and len(heard["threads"]) == 2, (said_, heard))
        buses.say(rtkit="grants")
        said_, heard = sound(["MakeThreadRealtimeWithPID", "parent", 0, 20], ["MakeThreadRealtimeWithPID", "parent", "parent", 20],
                             ["MakeThreadHighPriorityWithPID", "process", "parent", -11], ["MakeThreadHighPriorityWithPID", me, 0, -11])
        check("a thread of another process's, or another's thread as its own -> refused by the host, and RTKit is not asked",
              first(said_) == ["org.freedesktop.portal.Error.NotAllowed"] * 4 and not heard["threads"], (said_, heard))
        sandbox = Agent(run, "sandbox")
        boxed = lambda argv: sandbox.ask(op="run", argv=["env", "DBUS_SESSION_BUS_ADDRESS=unix:path=" + os.path.join(run, "session-bus")] + argv)
        elsewhere = boxed(["readlink", "/proc/self/ns/pid"])["stdout"].strip()
        buses.say()
        said_, heard = sound_said(boxed(sounds(own, ahead, ["Get", "MinNiceLevel"]))["stdout"]), buses.say()
        check("asked for from a sandbox, whose processes have other numbers there -> the error of what the host does not answer, and RTKit is not asked; its limits are anybody's",
              elsewhere.startswith("pid:") and elsewhere != os.readlink("/proc/self/ns/pid") and first(said_)
              == ["org.freedesktop.DBus.Error.UnknownMethod"] * 2 + ["Int32"] and not heard["threads"], (elsewhere, said_, heard))
        buses.say(rtkit="silent")
        waits = os.path.join(work, "waits.json")
        rig.run("linker", "sound", ["sh", "-c", 'exec "$@" > "$0"', waits] + sounds(own), background=True)
        time.sleep(0.6)
        done_, name = unanswered(settings)
        link = url("portal-rtkit-silent")
        link_ = rig.run("linker", "meanwhile", asker + [link])
        meanwhile = os.path.getsize(waits) == 0
        time.sleep(2.5)
        said_ = sound_said(open(waits).read())
        check("RTKit does not answer -> whoever asked is told so after two seconds, and everybody else is answered meanwhile",
              meanwhile and first(said_) == ["org.freedesktop.DBus.Error.NoReply"] and 1.9 < max(said_["seconds"]) < 2.5
              and name.endswith(".UnknownMethod") and done_["seconds"] < 1 and ended_with(link_, 0) and link_["seconds"] < 1, (meanwhile, said_, done_, link_))
        buses.say(rtkit=None)
        said_, _ = sound(own, ["Get", "RTTimeUSecMax"])
        check("no RTKit on the computer -> the bus's own word for that, at once",
              first(said_) == ["org.freedesktop.DBus.Error.ServiceUnknown"] * 2 and max(said_["seconds"], default=9) < 0.5, said_)
        buses.say(rtkit="grants")

        nowhere("file: is not for OpenURI -> a Response that it did not open, as the portal answers it", "file:///etc/hostname?" + SECRET)
        nowhere("nothing on the host to open it with -> a Response that it did not open", url("bare"), app="bare")
        stays("mailto: asked of the portal -> the host's own opener, as it was asked", "mailto:portal@example.com", by_portal=True, browser=False)

        # A desktop logs in, uses its own portal, and logs out.
        mark = rig.log_size(rig.host_log)
        buses.say(session="60", now={"Type": "wayland"})
        let_go = buses.until_owned_by(None)
        check("a desktop logs in, as logind tells of it -> the host lets go of the name at once, and says which sign it saw",
              let_go is not None and let_go < 1 and said("a desktop is logged in here (logind's session 60, wayland)", mark), (let_go, open(rig.host_log).read()[mark:]))
        times = {"logind has a new session": let_go}
        said_ = checked()
        check("... and `--check` says so", said_ == ["no -- a desktop is logged in here (logind's session 60, wayland)"], said_)
        link = url("portal-desktop")
        done_ = rig.run("linker", "a desktop's", asker + [link])
        theirs = buses.owner()
        check("... the next to ask gets that desktop's own portal, started by the bus, and the host has no part in it",
              ended_with(done_, 0) and len(rig.with_url("theirs", link)) == 1 and theirs not in (None, me)
              and not rig.with_url("host", link) and said("(process %s) has org.freedesktop.portal.Desktop" % theirs, mark), (done_, theirs))
        mark = rig.log_size(rig.host_log)
        buses.say(session="60", now={"State": "closing"})
        buses.say(session="60", ended=True)
        again = ours_again()
        time.sleep(0.1)
        behind = lambda pid: "xdg-desktop-portal (process %s) has been left behind by its desktop" % pid
        check("it logs out and leaves its portal behind -> the host takes the name from that at once, and that ends as it hears so",
              again is not None and again < 1 and said(behind(theirs), mark) and said(answers, mark) and [r["lost"] for r in rig.seen("theirs") if "lost" in r] == [True]
              and not os.path.exists("/proc/%s" % theirs), (again, theirs, rig.seen("theirs"), open(rig.host_log).read()[mark:]))
        # Anybody else's program, whatever it is there for, is left alone.
        buses.say(session="60", now={"Type": "wayland"})
        buses.until_owned_by(None)
        other = subprocess.Popen([sys.executable] + buses.theirs[1:])
        rig.procs.append(other)
        buses.until_owned_by(other.pid)
        buses.say(session="60", ended=True)
        time.sleep(1)
        left, mark = buses.owner(), rig.log_size(rig.host_log)
        rig.stop(other)
        again = ours_again()
        check("a program that is no desktop's portal has the name as the desktop logs out -> it is left to that, and taken at once when that has gone",
              left == other.pid and again is not None and again < 1 and said(answers, mark), (left, other.pid, again))

        # Each of the other signs, and each way they are told of.
        ways = {}
        def sign(what, says, words, away):
            mark = rig.log_size(rig.host_log)
            come = says()
            gone = buses.until_owned_by(None)
            notices = buses.until_owned_by(None, of=NOTICES)
            time.sleep(0.1)
            ok = gone is not None and gone < 1 and notices is not None and notices < 0.1 and said("a desktop is logged in here (%s)" % (words if isinstance(words, str) else words(come)), mark)
            away() if isinstance(words, str) else away(come)
            back, notices_back = ours_again(), buses.until_owned_by(me, of=NOTICES)
            ways[what] = (gone, notices, back, notices_back, ok and back is not None and back < 1 and notices_back is not None and notices_back < 0.1)
            times[what] = gone
        sign("a session on a terminal becomes a desktop's", lambda: buses.say(session="52", now={"Type": "x11"}), "logind's session 52, x11",
             lambda: buses.say(session="52", now={"Type": "tty"}))
        # That one's end is told to nobody: it goes on closing for as long as anything of it runs. But the process
        # that it began with has ended.
        leader = subprocess.Popen(["sleep", "600"])
        rig.procs.append(leader)
        sign("a desktop's session is closing", lambda: buses.say(session="61", now={"Type": "wayland", "Leader": leader.pid}), "logind's session 61, wayland",
             lambda: (buses.say(session="61", now={"State": "closing"}), rig.stop(leader)))
        sign("graphical-session.target is being started, never loaded before", lambda: buses.say(unit=["inactive", "start"]), "graphical-session.target",
             lambda: buses.say(unit=["inactive", ""]))
        sign("graphical-session.target runs", lambda: buses.say(unit=["active", ""]), "graphical-session.target", lambda: buses.say(unit=["inactive", ""]))
        # Nobody is told of a display server's end where it is killed, either. All of these with a text login alone.
        runtime, desktops = "/run/user/%d" % rig.uid, strangers_env("desktop")
        for kind, at in (("Wayland", runtime + "/wayland-7"), ("X11", "/tmp/.X11-unix/X7")):
            for goes, how in (("ends", signal.SIGTERM), ("is killed", signal.SIGKILL)):
                sign("a display server for %s that %s" % (kind, goes), lambda: rig.serve(at, desktops), lambda server: "the display of python3 (process %d), %s" % (server.pid, at),
                     lambda server: (server.send_signal(how), server.wait()))
                if how == signal.SIGKILL:
                    os.unlink(at)
        check("any other sign of a desktop has the host let go of the name, and of the notifications' with it, and its end take both again", len(ways) == 8 and all(w[-1] for w in ways.values()), ways)
        # With a user manager that takes a second and a half to answer.
        buses.say(slow=1.5)
        slow = {}
        for what, says, away in (("logind has a session", lambda: buses.say(session="62", now={"Type": "wayland"}), lambda _: buses.say(session="62", ended=True)),
                                 ("a display server", lambda: rig.serve(runtime + "/wayland-7", desktops), rig.stop)):
            come = says()
            slow[what] = buses.until_owned_by(None)
            away(come)
            time.sleep(0.2)
            buses.say(slow=0)
            assert ours_again() is not None
            buses.say(slow=1.5)
        buses.say(slow=0)
        check("a desktop logs in, and the user manager has too much to do to answer -> it is not waited for: the name is let go of at the first sign",
              all(t is not None and t < 0.2 for t in slow.values()), slow)
        times.update({what + ", the user manager slow": t for what, t in slow.items()})
        print("      (let go of after: %s)" % ", ".join("%s %d ms" % (what, t * 1000) for what, t in times.items() if t is not None), flush=True)
        still = []
        for id, now in (("c1", {"Type": "wayland", "Class": "greeter", "uid": 60578}), ("71", {"Type": "wayland", "uid": 1234}), ("72", {"Type": "wayland", "Class": "manager"})):
            buses.say(session=id, now=now)
            time.sleep(0.3)
            still.append(buses.owner() == me)
        check("a greeter's session, another user's, and a manager's are no desktop of this user's -> it stays the host's", all(still), still)
        # Displays that are nobody's desktop here. (The host's own two are there all the time.)
        x, elsewhere_ = "/tmp/.X11-unix/X%d", flatpak["XDG_RUNTIME_DIR"]
        served, still, mark = [], [], rig.log_size(rig.host_log)
        for n, more in ((20, {"DBUS_SESSION_BUS_ADDRESS": "unix:path=" + elsewhere_ + "/bus"}), (21, {"XDG_RUNTIME_DIR": elsewhere_})):
            served.append(rig.serve(x % n, dict(desktops, **more)))
        for n, leaves in ((22, []), (23, ["setsid", "-f"])):
            rig.run("linker", "a display of its own", leaves + [sys.executable, "-I", os.path.join(work, "server.py"), x % n], background=True)
        dead = socket.socket(socket.AF_UNIX)
        dead.bind(x % 24)
        dead.close()
        for _ in range(20):
            time.sleep(0.05)
            still.append(buses.owner() == me)
        check("a display on another session bus, one with another runtime folder, two of an application's of the host's, and what is left of a dead one -> it stays the host's",
              all(still) and all(os.path.exists(x % n) for n in range(20, 25)) and not said("not answered by this host", mark), (still, open(rig.host_log).read()[mark:]))
        for server in served:
            rig.stop(server)
        subprocess.run(["pkill", "-f", "server.py " + x[:-2]])
        os.unlink(x % 24)

        # Taken from the host, as `xdg-desktop-portal --replace` would.
        took = buses.bus.request_name(PORTAL, dbus.bus.NAME_FLAG_REPLACE_EXISTING) == dbus.bus.REQUEST_NAME_REPLY_PRIMARY_OWNER
        time.sleep(0.5)
        theirs = buses.owner() == os.getpid() and said("(process %d) has %s" % (os.getpid(), PORTAL), mark)
        buses.bus.release_name(PORTAL)
        check("somebody takes the name from the host -> theirs until they let go of it", took and theirs and ours_again() is not None, (took, theirs, buses.owner()))

        # What tells nobody: a display in a folder where nobody would look for one, that the user manager is told
        # of. And the net under it.
        plain = ["HOME=/home/someone", "PATH=/usr/bin"]
        buses.say(environment=plain + ["DISPLAY=:7", "WAYLAND_DISPLAY=wayland-9"])
        buses.say(session="73")
        time.sleep(0.5)
        check("the user manager has the displays of a desktop that has gone -> nobody answers there, and the name stays the host's", buses.owner() == me, buses.owner())
        at = os.path.join(elsewhere_, "a-display")
        server = rig.serve(at, desktops)
        buses.say(environment=plain + ["WAYLAND_DISPLAY=" + at])
        time.sleep(0.5)
        before, mark, link = buses.owner(), rig.log_size(rig.host_log), url("portal-unseen")
        done_ = rig.run("linker", "unseen", asker + [link])
        after, seen = buses.owner(), json.loads(done_["stdout"])["seen"]
        check("a display in the user manager's environment, told to nobody -> the first link asked for has the host look, and the name is free before the answer: that nobody is here, and nothing is opened",
              before == me and after is None and [e[:2] for e in seen] == [["error", "org.freedesktop.DBus.Error.ServiceUnknown"]] and places(link) == in_no_place
              and said("(WAYLAND_DISPLAY in the user manager's environment)", mark), (before, after, done_, places(link)))
        done_ = rig.run("linker", "again", asker + [link])
        theirs = buses.owner()
        check("... and asked again, the desktop's own portal has it", ended_with(done_, 0) and len(rig.with_url("theirs", link)) == 1 and theirs not in (None, me), (done_, theirs))
        time.sleep(5)  # for room in the log, after all these
        mark = rig.log_size(rig.host_log)
        server.kill()
        again = ours_again()
        time.sleep(0.1)
        check("... and when that display's server has been killed, told by its end alone, the host has the name again, though the user manager still names it",
              again is not None and again < 1 and said(behind(theirs), mark), (again, buses.owner(), open(rig.host_log).read()[mark:]))
        buses.say(environment=plain)

        # logind and the user manager there, and silent.
        time.sleep(1.1)
        mark = rig.log_size(rig.host_log)
        buses.says.send_signal(signal.SIGSTOP)
        done_, name = unanswered(settings)
        away = buses.owner() is None and said("nothing here says whether a desktop is logged in", mark)
        buses.says.send_signal(signal.SIGCONT)
        check("logind and the user manager do not answer -> the name is let go of; they do after all -> it is taken again, by their answer",
              away and ours_again() is not None, (away, done_, buses.owner()))

        # The bus standing still, with the host's thread waiting on it: the host itself does not.
        buses.procs["bus"].send_signal(signal.SIGSTOP)
        buses.say(session="74")
        time.sleep(0.3)
        began = time.time()
        answer = rig.ask("link linker " + url("bus-stopped"))
        took = time.time() - began
        buses.procs["bus"].send_signal(signal.SIGCONT)
        check("the session bus stands still, the portal's thread waiting for it -> the host goes on answering", answer.startswith("here ") and took < 0.5, (answer, took))

        # No clock, the host's look at the sound graph included: it hears of that by its own connection to PipeWire,
        # and starts none of PipeWire's programs, each of which would ask the portal for RTKit's limits.
        time.sleep(1)  # for the look that waited on the bus to end
        asked = buses.say(environment=plain)["asked"]
        time.sleep(6)
        heard = buses.say(environment=plain)
        check("nothing happens for six seconds -> nobody is asked anything",
              heard["asked"] == asked and heard["limits"] == [] and buses.owner() == me, (asked, heard))

    def pressed():
        """More asked of the portal than anybody has to ask, and longer things, with nobody attached."""
        link, mark = url("portal-crowd"), rig.log_size(rig.host_log)
        out, waits, until = in_background("linker", "crowd", crowd(2000, link)), [], time.time() + 60
        while of_a_crowd(open(out).read()) is None and time.time() < until:
            began = time.time()
            rig.ask("list", wait=60)
            waits.append(time.time() - began)
            time.sleep(0.005)
        settle()
        said_, went = of_a_crowd(open(out).read()) or {}, by_address(link)
        lines = open(rig.host_log, errors="replace").read()[mark:].count("too many links are asked for at once")
        check("two thousand links at once -> the host goes on answering what else it is asked, at once each time; what it can open is opened, once each, and the rest told so at once",
              len(waits) > 5 and max(waits) < 0.5 and said_.get("replied") is not None and said_["replied"] < 10 and 16 <= said_["requests"] < 200
              and said_["refused"] == {"LimitsExceeded": 2000 - said_["requests"]} and said_["ended"] == {"0": said_["requests"]}
              and len(went) == said_["requests"] and set(went.values()) == {1} and 1 <= lines < 40,
              (said_, "the longest wait of %d: %.3f s" % (len(waits), max(waits, default=0)), len(went), lines))
        stays("... and the next link is opened as ever", url("portal-after-the-crowd"), by_portal=True)
        link = url("portal-too-long")
        done_ = rig.run("linker", "long things", [sys.executable, "-I", os.path.join(work, "long.py"), link], timeout=70)
        said_ = json.loads(done_["stdout"] or "{}")
        others = {what: how for what, how in said_.items() if how[1] != ("UnknownMethod" if what == "an object's path" else "InvalidArgs") or how[0] > 2}
        check("names, addresses, options and paths of up to 28 MiB -> the error for that, at once each, and nothing opened",
              len(said_) == 8 and not others and not by_address(link), (others, len(said_), by_address(link), done_["stderr"]))
        stays("... and the next link is opened as ever", url("portal-after-the-long"), by_portal=True)
        # More than two of them, and within a minute.
        done_ = subprocess.run([sys.executable, "-I", os.path.join(work, "longest.py")], env=strangers_env("longest"), capture_output=True, text=True, timeout=300)
        said_ = json.loads(done_.stdout or "{}")
        check("calls as long as the bus takes any, which it hands on longer than that -> refused like any other that is too long, and the host has the name on the same connection as before",
              [how[:2] for how in said_.get("got", [])] == [[less, "InvalidArgs"] for less in (0, 8, 16, 24)] and said_["same"] and rig.buses.owner() == rig.host.pid,
              (said_, done_.stderr[-600:], open(rig.host_log).read()[mark:][-600:]))
        stays("... and the next link is opened as ever", url("portal-after-the-longest"), by_portal=True)
        deaf, waits = socket.socket(socket.AF_UNIX), []
        deaf.connect(rig.control)
        deaf.sendall(b"list\n" * 2000)
        for _ in range(20):
            began, listed = time.time(), rig.ask("list")
            waits.append(round(time.time() - began, 3) if listed.endswith("end") else listed)
        deaf.close()
        check("a program that asks the host itself two thousand times and reads no answer -> hung up on, and the host goes on answering the others",
              all(isinstance(wait, float) and wait < 1 for wait in waits), waits)

    def notified():
        """Whose the notifications' name is, which some desktops' own servers ask for once."""
        buses, me = rig.buses, rig.host.pid
        env = strangers_env("notified")

        def tell(summary):
            """An application has something to say: whoever answered."""
            return subprocess.run(["gdbus", "call", "--session", "--dest", NOTICES, "--object-path", "/org/freedesktop/Notifications", "--method", NOTICES + ".Notify",
                                   "Rig", "0", "", summary, "made up", "[]", "{}", "3000"], env=env, capture_output=True, text=True, timeout=30).returncode == 0

        def heard(words, mark):
            deadline = time.time() + 5
            while time.time() < deadline:
                if words in open(rig.host_log, errors="replace").read()[mark:]:
                    return True
                time.sleep(0.02)
            return False
        mark = rig.log_size(rig.host_log)
        check("no desktop is logged in -> the host has the notifications' name, and what an application says is on its card",
              buses.until_owned_by(me, of=NOTICES) is not None and tell("nobody's") and heard('from "Rig"', mark), open(rig.host_log).read()[mark:])
        ways, runtime = {}, "/run/user/%d" % rig.uid
        for what, comes, goes in (("a compositor", lambda: rig.serve(runtime + "/wayland-6", env), rig.stop), ("an X server", lambda: rig.serve("/tmp/.X11-unix/X6", env), rig.stop),
                                  ("logind's session", lambda: buses.say(session="80", now={"Type": "x11"}), lambda _: buses.say(session="80", ended=True))):
            mark = rig.log_size(rig.host_log)
            come = comes()
            # Its server at once, and again, as if it had crashed.
            said_ = []
            for turn in range(2):
                server = subprocess.Popen([sys.executable, "-I", os.path.join(work, "notified.py"), buses.session], env=env, stdout=subprocess.PIPE, text=True)
                rig.procs.append(server)
                said_.append(server.stdout.readline().strip())
                if turn == 0:
                    rig.stop(server)
            told_ = False
            if said_[-1] == "has it":
                # For which the host waits two seconds.
                heard("watching what they are told", mark)
                tell("of " + what)
                said_.append(server.stdout.readline().strip())
                told_ = heard('from "Rig", heard on its way to this desktop\'s own server', mark)
            goes(come)
            rig.stop(server)
            again = buses.until_owned_by(me, of=NOTICES)
            ways[what] = (said_, told_, again, said_ == ["has it", "has it", "of " + what] and told_ and again is not None and again < 1)
        check("a desktop comes, whose own server asks for the notifications' name once -> it has it, and once more if it starts again; the host hears what it is told, and has the name when the desktop has gone",
              all(w[-1] for w in ways.values()), ways)

    def x_servers():
        """Real X servers, that nobody uses yet. Whoever connects to one and hangs up has it begin anew, and end every
        connection that it has by then, its display manager's; and one that is to end when nobody is left does."""
        buses, me = rig.buses, rig.host.pid
        plain, tried, said_ = ["-nolisten", "tcp"], {}, {}
        if shutil.which("Xvfb"):
            tried["Xvfb"] = ["Xvfb", ":40", "-screen", "0", "640x480x24"], {}
        if shutil.which("Xwayland"):
            tried["Xwayland"] = ["Xwayland", ":40", "-geometry", "320x240"], {"WAYLAND_DISPLAY": rig.app_env("linker")["WAYLAND_DISPLAY"]}
        if not tried:
            return print("(neither Xvfb nor Xwayland here: that no X server is touched is not tried)")
        for what, (argv, more) in tried.items():
            for turn, last in enumerate((plain, plain, plain + ["-terminate"])):
                buses.until_owned_by(me)
                out = os.path.join(work, "ready-%s-%d.txt" % (what, turn))
                server = subprocess.Popen([sys.executable, "-I", os.path.join(work, "ready.py")] + argv + last, env=dict(strangers_env("desktop"), **more), stdin=subprocess.PIPE, stdout=open(out, "w"))
                rig.procs.append(server)
                gone = buses.until_owned_by(None)
                time.sleep(2)
                said_["%s, turn %d" % (what, turn + 1)] = open(out).read().split("\n")[:-1], gone is not None and gone < 1
                server.stdin.close()
                server.wait(timeout=20)
        back = buses.until_owned_by(me)
        check("a real X server (%s) that has no client yet is a desktop's from the first, and is not touched -> it is ready once and not again, and one started with -terminate runs on" % ", ".join(tried),
              all(each == (["ready"], True) for each in said_.values()) and back is not None, (said_, back))

    def login_screens():
        """An X server of the system's that finds its number itself, as SDDM starts it for its login screen: that leaves no
        lock. (Xwayland, called `X` here; that it is root's is what `ROOTS` tells the host.)"""
        if not shutil.which("Xwayland"):
            return print("(no Xwayland here: a login screen's X server is not tried)")
        write(os.path.join(work, "roots.c"), ROOTS)
        roots, status, x = (os.path.join(work, name) for name in ("roots.so", "roots", "X"))
        subprocess.run(["cc", "-shared", "-fPIC", "-o", roots, roots[:-2] + "c", "-ldl"], check=True)
        os.makedirs(status)
        os.symlink(shutil.which("Xwayland"), x)
        buses, link, before = Buses(rig, "/run/user/%d/other-greeter" % rig.uid), url("portal-at-the-login-screen"), rig.log_size(rig.host_log)
        buses.say(session="52")
        buses.say(session="c1", now={"Type": "x11", "Class": "greeter", "uid": 964})
        env = strangers_env("greeter", buses, buses.runtime)

        def x_server(started_by):
            reads, writes = os.pipe()
            server = subprocess.Popen([x, "-displayfd", str(writes), "-nolisten", "tcp", "-noreset"], pass_fds=[writes], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                                      preexec_fn=lambda: write("%s/%d" % (status, os.getpid()), "Name:\tX\nUid:\t%d\t0\t0\t0\n" % started_by),
                                      env=dict(env, WAYLAND_DISPLAY="/run/user/%d/%s" % (rig.uid, rig.app_env("linker")["WAYLAND_DISPLAY"])))
            rig.procs.append(server)
            os.close(writes)
            number = os.read(reads, 16).decode().strip()
            os.close(reads)
            return server, os.path.exists("/tmp/.X11-unix/X" + number) and not os.path.exists("/tmp/.X%s-lock" % number)

        def both(pid):
            return [buses.until_owned_by(pid), buses.until_owned_by(pid, of=NOTICES)]
        # (The host first: its own X server would take the socket of one that is this user's and has no lock.)
        host, log = rig.other_host("greeter", buses, {"LD_PRELOAD": roots, "ROOTS": status})
        had = both(host.pid)
        greeter, no_lock = x_server(0)
        time.sleep(1)
        has = had + both(host.pid)
        done_ = subprocess.run(asker + [link], env=env, capture_output=True, text=True, timeout=30)
        settle()
        check("nobody is logged in, and the login screen's X server has no lock, as SDDM's -> the host has both names, and a link asked of it is opened: no desktop's portal is started for it",
              no_lock and None not in has and ended_with({"stdout": done_.stdout}, 0) and len(rig.with_url("host", link)) == 1 and not rig.with_url("theirs", link), (no_lock, has, done_, places(link), open(log).read()[-900:]))
        turns = []
        for turn in range(2):
            buses.say(session="62", now={"Type": "x11"})
            turns.append(both(None))
            buses.say(session="62", ended=True)
            # A login screen has a new one after each logout.
            rig.stop(greeter)
            greeter, _ = x_server(0)
            turns.append(both(host.pid))
        check("... somebody logs in there, twice -> the host lets go of both at once, and has them again after each logout", all(None not in took and max(took) < 1 for took in turns), turns)
        mark = rig.log_size(log)
        server, no_lock = x_server(rig.uid)
        took = both(None)
        rig.stop(server)
        back = both(host.pid)
        check("... one more such server, with the system's rights and started by this user -> it is a desktop's, by its own name, until it ends",
              no_lock and None not in took + back and "the display of X (process %d)" % server.pid in open(log).read()[mark:], (no_lock, took, back, open(log).read()[mark:]))
        check("... and to another host here, which may read what they have open, they are of another session bus: it has its name all the while",
              rig.buses.owner() == rig.host.pid and "not answered by this host" not in open(rig.host_log).read()[before:], (rig.buses.owner(), rig.host.pid, open(rig.host_log).read()[before:]))
        rig.stop(greeter)
        rig.stop(host)
        buses.stop()

    def gone_for_a_moment():
        """logind, or the user manager, away as while its package is upgraded: nobody says that there is no
        desktop. The host has the portal's name when this begins, and when it ends."""
        buses, me = rig.buses, rig.host.pid

        def away(name):
            """Who had the portal's name while this one was gone, and in the half second after."""
            buses.say(names={name: False})
            had, until = [], time.time() + 1.2
            while time.time() < until:
                had.append(buses.owner())
                time.sleep(0.004)
            buses.say(names={name: True})
            until = time.time() + 0.5
            while time.time() < until:
                had.append(buses.owner())
                time.sleep(0.004)
            return had

        logind, manager = "org.freedesktop.login1", "org.freedesktop.systemd1"
        got = {}
        for name, comes, goes in ((logind, dict(session="80", now={"Type": "wayland"}), dict(session="80", ended=True)),
                                  (manager, dict(unit=["active", ""]), dict(unit=["inactive", ""]))):
            buses.say(**comes)
            let_go = buses.until_owned_by(None)
            had = away(name)
            buses.say(**goes)
            back = buses.until_owned_by(me)
            got[name] = let_go is not None and set(had) == {None} and back is not None and back < 1, (let_go, len(had), set(had), back)
        check("a desktop is logged in, and who knows of it is gone for a moment, logind or the user manager -> the portal's name, free as it is, is not taken; it is when the desktop has gone",
              all(ok for ok, _ in got.values()), got)
        got = {}
        for name in (logind, manager):
            mark = rig.log_size(rig.host_log)
            had = away(name)
            # While it is gone the name is nobody's from the moment that is heard of; then it is taken again.
            gone = had[:had.index(None)] if None in had else None
            got[name] = (gone is not None and set(gone) <= {me} and len(gone) < 100 and buses.until_owned_by(me) is not None
                         and "nothing here says whether a desktop is logged in" in open(rig.host_log).read()[mark:]), (len(had), gone and len(gone), set(had))
        check("nobody is logged in, and one of them is gone for a moment -> the name is let go of until it is back", all(ok for ok, _ in got.values()), got)

    def other_hosts():
        """Hosts told to leave the portal alone, or on another kind of computer."""
        runtime = lambda name: "/run/user/%d/other-%s" % (rig.uid, name)
        why = lambda log: open(log).read().partition("portal: links asked of the desktop portal here are ")[2].partition("\n")[0]

        def slept(host):
            """How often the portal's thread has gone to sleep."""
            for task in os.listdir("/proc/%d/task" % host.pid):
                status = open("/proc/%d/task/%s/status" % (host.pid, task)).read()
                if status.startswith("Name:\tportal\n"):
                    return [l for l in status.splitlines() if "ctxt_switches" in l]

        def waits_of(host):
            """How often each thread of what is here has gone to sleep, by its name (which the kernel cuts)."""
            of = {}
            for task in os.listdir("/proc/%d/task" % host.pid):
                said_ = dict(line.split(":\t", 1) for line in open("/proc/%d/task/%s/status" % (host.pid, task)).read().splitlines() if ":\t" in line)
                if said_["Name"] in ("portal", "closing", "notifications", "notifications-w", "spatiand-host-w", "spatiand-host-c"):
                    of[said_["Name"]] = of.get(said_["Name"], 0) + int(said_["voluntary_ctxt_switches"])
            return of

        def sleeps(host, seconds):
            """How often it did in each stretch of so many seconds: until it did not once, or did with nothing new in the folders
            that it hears of. Those are on the way to a bus that is not to be had, and this computer's own: each login over
            ssh writes a file in /run (its motd). The host is woken for that, and passes over it."""
            changed = lambda: [os.stat(folder).st_mtime_ns for folder in ("/", "/run", "/run/user")]
            stretches = []
            while len(stretches) < 10:
                then, before = changed(), slept(host)
                time.sleep(seconds)
                after, now = slept(host), changed()
                stretches.append([before, after])
                if before is None or before == after or then == now:
                    break
            return stretches

        def slept_on(stretches):
            return stretches[-1][0] is not None and stretches[-1][0] == stretches[-1][1]
        for name, variable in (("off", "SPATIAND_PORTAL"), ("here", "SPATIAND_LINKS")):
            buses = Buses(rig, runtime(name))
            buses.say(session="52")
            host, log = rig.other_host(name, buses, {variable: name})
            time.sleep(1)
            check("a host with %s=%s never asks for the name" % (variable, name),
                  buses.owner() is None and why(log) == "not answered by this host: %s=%s is set for this host" % (variable, name), (buses.owner(), why(log)))
            has = [buses.until_owned_by(host.pid, of=NOTICES)]
            server = rig.serve(buses.runtime + "/wayland-0", strangers_env("desk-" + name, buses, buses.runtime))
            has.append(buses.until_owned_by(None, of=NOTICES))
            rig.stop(server)
            has.append(buses.until_owned_by(host.pid, of=NOTICES))
            check("... but for the notifications' name as any other does: while no desktop is there", None not in has and has[1] < 1 and buses.owner() is None, (has, buses.owner()))
            rig.stop(host)
            buses.stop()
        # A desktop that was there before the host, on a terminal's login.
        buses = Buses(rig, runtime("desk"))
        buses.say(session="52")
        server = rig.serve(buses.runtime + "/wayland-0", strangers_env("desk", buses, buses.runtime))
        host, log = rig.other_host("desk", buses)
        words = "a desktop is logged in here (the display of python3 (process %d), %s/wayland-0)" % (server.pid, buses.runtime)
        time.sleep(1)
        left = buses.owner() is None and buses.owner(NOTICES) is None and why(log) == "not answered by this host: " + words
        rig.stop(server)
        check("a host started where a display server of this user's is running -> it leaves both names alone, and has them at once when that has ended",
              left and None not in [buses.until_owned_by(host.pid, of=of) for of in (PORTAL, NOTICES)], (words, why(log), buses.owner(), buses.owner(NOTICES)))
        rig.stop(host)
        buses.stop()
        # Neither logind nor a user manager, as in a container.
        for name, theirs, taken in (("unsaid", True, False), ("alone", False, True)):
            buses = Buses(rig, runtime(name), theirs=theirs)
            host, log = rig.other_host(name, buses, {} if theirs else {"DBUS_SYSTEM_BUS_ADDRESS": "unix:path=/run/user/%d/nowhere" % rig.uid})
            time.sleep(1)
            check("nobody to say whether a desktop is logged in, and the bus has %s portal to start -> the name is %s" % (("a", "left alone") if theirs else ("no", "the host's")),
                  buses.owner() == (host.pid if taken else None) and (why(log) == "answered by this host" if taken else "nothing here says whether" in why(log)), (buses.owner(), why(log)))
            if taken:
                env = dict(rig.base_env(os.path.join(work, "alone"), runtime(name)), **buses.env())
                said_ = sound_said(subprocess.run(sounds(own, ["Get", "MinNiceLevel"], ["Get", "version"]), env=env, capture_output=True, text=True, timeout=30).stdout)
                check("... a real-time thread asked of it, where there is no system bus to ask RTKit on -> an error at once",
                      said_["got"] == [["org.freedesktop.portal.Error.Failed", "RealtimeKit was not found"]] * 2 + [["UInt32", 1]] and max(said_["seconds"], default=9) < 0.5, said_)
            rig.stop(host)
            buses.stop()
        # The system bus there, and standing still. (Without PipeWire's programs: nobody asks anything.)
        buses = Buses(rig, runtime("still"))
        buses.say(session="52", rtkit="grants")
        buses.procs["system-bus"].send_signal(signal.SIGSTOP)
        host, log = rig.other_host("still", buses, {"PATH": rig.real_bin})
        time.sleep(1)
        stretches = sleeps(host, 6)
        left = buses.owner() is None and "nothing here says whether" in why(log) and slept_on(stretches)
        buses.procs["system-bus"].send_signal(signal.SIGCONT)
        buses.say(unit=["inactive", ""])
        check("the system bus stands still as the host starts -> the name is left alone, and nobody goes on asking; it moves again -> the next event gives the host the name",
              left and buses.until_owned_by(host.pid) is not None, (stretches, buses.owner(), open(log).read()[-900:]))
        time.sleep(1.2)
        buses.procs["system-bus"].send_signal(signal.SIGSTOP)
        env = dict(rig.base_env(os.path.join(work, "still"), runtime("still")), **buses.env())
        # (`gdbus call` asks twice, and the second would be for the desktop's portal that the first made room for.)
        done_ = sound_said(subprocess.run(sounds(["Get", "MinNiceLevel"]), env=env, capture_output=True, text=True, timeout=30).stdout)
        let_go = buses.owner() is None and first(done_) == ["org.freedesktop.DBus.Error.ServiceUnknown"]
        time.sleep(1)
        stretches = sleeps(host, 6)
        buses.procs["system-bus"].send_signal(signal.SIGCONT)
        took = buses.until_owned_by(host.pid)
        check("it stands still later, and the host asks logind -> the name is let go of, and nobody goes on asking; it moves again -> logind's late answer gives the host the name",
              let_go and slept_on(stretches) and took is not None, (done_, let_go, stretches, took))
        rig.stop(host)
        buses.stop()
        # With no session bus as it starts, then with one, and that one started anew again and again, as when
        # it is upgraded. (Nobody to ask about a desktop: they would have to come back too.)
        buses = Buses(rig, runtime("restarted"), theirs=False, there=False)
        host, log = rig.other_host("restarted", buses, {"DBUS_SYSTEM_BUS_ADDRESS": "unix:path=/run/user/%d/nowhere" % rig.uid})
        none = why(log)
        time.sleep(1)
        stretches = sleeps(host, 4)
        buses.start("bus")
        took = [buses.until_owned_by(host.pid)]
        check("a host started where there is no session bus -> its log says so, and nobody goes on trying; when there is one -> it has the name there, at once",
              "there is no session bus here for an application to ask on" in none and slept_on(stretches) and took[0] is not None and took[0] < 1, (none, stretches, took))
        for _ in range(4):
            rig.stop(buses.procs["bus"])
            time.sleep(0.3)
            buses.start("bus")
            took.append(buses.until_owned_by(host.pid))
        env, link = strangers_env("restarted-asker", buses, buses.runtime), url("portal-restarted")
        done_ = subprocess.run(asker + [link], env=env, capture_output=True, text=True, timeout=30)
        settle()
        check("... and the session bus is restarted four times within a minute -> the host has the name each time, and a link asked of it is opened",
              all(t is not None and t < 1 for t in took) and ended_with({"stdout": done_.stdout}, 0) and len(rig.with_url("host", link)) == 1,
              (took, done_, open(log).read()[-900:]))
        rig.stop(host)
        buses.stop()
        # With none of the system's watches left (128 of them, for all that an account runs): as far as this host is
        # told, while a file is there. (Not by using them up: they are this account's own.)
        used_up, none_left = os.path.join(rig.work, "used-up"), os.path.join(rig.work, "none-left.so")
        subprocess.run(["cc", "-shared", "-fPIC", "-x", "c", "-o", none_left, "-"], check=True, text=True, input="""
            #include <errno.h>
            #include <stdlib.h>
            #include <sys/syscall.h>
            #include <unistd.h>
            int inotify_init1(int flags) {
                if (access(getenv("SPATIAND_USED_UP"), F_OK) == 0) { errno = EMFILE; return -1; }
                return syscall(SYS_inotify_init1, flags);
            }""")
        lacking = {"DBUS_SYSTEM_BUS_ADDRESS": "unix:path=/run/user/%d/nowhere" % rig.uid, "LD_PRELOAD": none_left, "SPATIAND_USED_UP": used_up}
        instances = lambda host: sum("inotify" in os.readlink(e.path) for e in os.scandir("/proc/%d/fd" % host.pid) if os.path.islink(e.path))
        buses = Buses(rig, runtime("watches"), theirs=False)
        host, log = rig.other_host("watches", buses, lacking)
        took = [buses.until_owned_by(host.pid)]
        at_rest = instances(host)
        open(used_up, "w").close()
        for _ in range(2):
            rig.stop(buses.procs["bus"])
            time.sleep(0.3)
            buses.start("bus")
            took.append(buses.until_owned_by(host.pid))
        check("a host at rest holds three of the 128 watches an account has (the settings', the portal's, PipeWire's); with none left, the session bus is restarted twice -> it has the name there each time, at once",
              at_rest == 3 and all(t is not None and t < 1 for t in took), (at_rest, took, open(log).read()[-900:]))
        rig.stop(host)
        buses.stop()
        buses = Buses(rig, runtime("watchless"), theirs=False, there=False)
        host, log = rig.other_host("watchless", buses, lacking)
        time.sleep(1)
        none, stretches = instances(host), sleeps(host, 4)
        os.remove(used_up)
        rig.wait_log(log, "a bus's coming back is told of here again", 10, "the host's word that it has a watch")
        buses.start("bus")
        took = buses.until_owned_by(host.pid)
        check("a host that starts with none left, and no session bus -> it says so and the portal's thread sleeps on; once there are some, and then the bus -> it has the name there, at once",
              none == 0 and "a bus's coming back is not told of here" in open(log).read() and slept_on(stretches) and took is not None and took < 1,
              (none, stretches, took, open(log).read()[-900:]))
        rig.stop(host)
        buses.stop()
        # Thrown off the bus, which goes on. (The host comes to it by way of the rig.)
        buses = Buses(rig, runtime("cut"))
        buses.say(session="52")
        through = Through(os.path.join(buses.runtime, "through"), buses.session.partition("=")[2])
        host, log = rig.other_host("cut", buses, {"DBUS_SESSION_BUS_ADDRESS": through.address})
        env = strangers_env("cut-off", buses, buses.runtime)

        def who():
            try:
                return str(buses.bus.get_name_owner(PORTAL))
            except dbus.DBusException:
                return None

        def cut():
            """How long until another connection has the name."""
            before, began = who(), time.time()
            through.cut()
            while time.time() - began < 5:
                if who() not in (None, before):
                    return time.time() - began
                time.sleep(0.005)

        buses.until_owned_by(os.getpid())
        again, link = cut(), url("portal-cut")
        done_ = subprocess.run(asker + [link], env=env, capture_output=True, text=True, timeout=30)
        settle()
        check("the bus closes the host's connection, and is still there -> the host has the name again at once on another, and a link asked of it is opened",
              again is not None and again < 1 and ended_with({"stdout": done_.stdout}, 0) and len(rig.with_url("host", link)) == 1
              and "the connection to the session bus is gone" in open(log).read() and "it has been made again" in open(log).read(), (again, done_, open(log).read()[-900:]))
        # So many (`bus::IN_A_ROW`), of which the first is behind it, or two are where that has lasted long enough
        # not to count.
        took, ways, last = [], 0, cut()
        while last is not None and len(took) < 8:
            took, ways, last = took + [last], max(ways, len(through.ways)), cut()
        time.sleep(1)
        # (The host's notifications have a connection of their own, and try again in their own time.)
        alone = last is None and who() is None and host.poll() is None and "there is no session bus here" in open(log).read().rpartition("portal: links asked of")[2]
        buses.say(session="90")
        until = time.time() + 5
        while who() is None and time.time() < until:
            time.sleep(0.005)
        done_ = subprocess.run(asker + [link + "&again"], env=env, capture_output=True, text=True, timeout=30)
        settle()
        check("... and does so seven times more, one after the other -> it has it again each time but the last, when it waits for a reason; somebody logs in, and it has the name and opens a link",
              len(took) in (6, 7) and all(t < 1 for t in took) and 1 <= ways <= 2 and alone and "it is made again when something says that the bus is there" in open(log).read()
              and who() is not None and ended_with({"stdout": done_.stdout}, 0) and len(rig.with_url("host", link + "&again")) == 1,
              (took, ways, last, alone, who(), done_, open(log).read()[-1500:]))
        rig.stop(host)
        buses.stop()
        # Handed what takes long to close.
        buses = Buses(rig, runtime("handed"))
        buses.say(session="52")
        host, log = rig.other_host("handed", buses)
        buses.until_owned_by(host.pid)
        env, link, has = strangers_env("hands", buses, buses.runtime), url("portal-handed"), lambda: len(os.listdir("/proc/%d/fd" % host.pid))

        def whats_open():
            of = "/proc/%d/fd" % host.pid
            return {n: os.readlink(os.path.join(of, n)) for n in os.listdir(of) if os.path.islink(os.path.join(of, n))}

        def handed(calls, what, link):
            """What so many calls are answered with, who has the name then, what descriptors the host has at most,
            and whether a link asked of it is opened."""
            one = subprocess.Popen([sys.executable, "-I", os.path.join(work, "hands.py"), str(calls), what], env=env, stdout=subprocess.PIPE, text=True)
            rig.procs.append(one)
            most, said_ = has(), []
            while not select.select([one.stdout], [], [], 0.002)[0] and len(said_) < 15000:
                said_.append(has())
            got = json.loads(one.stdout.readline() or "[]") if select.select([one.stdout], [], [], 0)[0] else None
            most, began = max([most] + said_), time.time()
            done_ = subprocess.run(asker + [link], env=env, capture_output=True, text=True, timeout=30)
            took = time.time() - began
            settle()
            opened = ended_with({"stdout": done_.stdout}, 0) and len(rig.with_url("host", link)) == 1 and took < 3
            return got, who(), most, opened, (done_, round(took, 2))
        # (The name is its own before it has started all of itself.)
        settle()
        at_first, mine = whats_open(), who()
        before = len(at_first)
        got, now, most, opened, rest = handed(3, "plain", link)
        until = time.time() + 2
        while has() > before and time.time() < until:
            time.sleep(0.01)
        check("calls with sockets that take an hour to close -> each is answered at once, and so is whoever asks next; the host has closed them all, and is on the bus as before",
              [answer for answer, *_ in got or []] == ["UnknownMethod"] * 3 and all(max(took) < 0.5 for _, *took in got)
              and opened and now == mine and has() <= before, (got, now, mine, before, most, [it for it in whats_open().items() if it not in at_first.items()], rest))
        # (Four of them bring as many as may wait. The next is the last that the bus hands over; with one more it
        # would be the bus that nobody gets an answer from, for an hour.)
        got, now, most, opened, rest = handed(5, "inside", link + "&2")
        lost = open(log).read()
        check("... and with sockets in whose queues those are, which nobody can close sooner, more than may wait -> the others are answered all the same; the host comes to the bus anew, and opens a link",
              [answer for answer, *_ in got or []] == ["UnknownMethod"] * 4 + ["NoReply"] and all(max(took) < 0.5 for _, *took in got)
              and opened and now not in (None, mine) and buses.owner() == host.pid and most < before + 5 * 16 + 8 and "more descriptors came on it than can be closed" in lost
              and "it has been made again" in lost, (got, now, mine, before, most, rest, lost[-900:]))
        mine = now
        got, now, most, opened, rest = handed(2, "kept", link + "&3")
        check("... where the bus hands over nothing more -> a call that has any is refused by the bus, the host stays where it is, and opens a link",
              [answer for answer, *_ in got or []] == ["NotSupported"] * 2 and opened and now == mine, (got, now, mine, before, most, rest))
        began = time.time()
        host.send_signal(signal.SIGTERM)
        try:
            code = host.wait(timeout=20)
        except subprocess.TimeoutExpired:
            code = "did not end"
        check("... and it is stopped while those still wait to be closed -> it ends in time", code == 0 and time.time() - began < 3, (code, time.time() - began))
        rig.stop(host)
        buses.stop()
        # Somebody who asks and reads no answer. Each of those counts against the host with the bus, for as long as it
        # lies there: from a gigabyte on that hears nothing more of the host, and here from two megabytes on. (Then
        # that one asks no more: as it goes on, so does this.)
        buses = Buses(rig, runtime("unread"), unread=2 << 20)
        buses.say(session="52")
        host, log = rig.other_host("unread", buses)
        buses.until_owned_by(host.pid)
        env, link, mine = strangers_env("unread", buses, buses.runtime), url("portal-unread"), who()
        one = subprocess.Popen([sys.executable, "-I", os.path.join(work, "unread.py")], env=env, stdout=subprocess.PIPE, text=True)
        rig.procs.append(one)
        asks, began, took = one.stdout.readline().strip(), time.time(), None
        time.sleep(2)
        one.send_signal(signal.SIGSTOP)
        while took is None and time.time() - began < 20:
            time.sleep(0.05)
            took = round(time.time() - began, 2) if who() not in (None, mine) else None
        began = time.time()
        done_ = subprocess.run(asker + [link], env=env, capture_output=True, text=True, timeout=30)
        soon = round(time.time() - began, 2)
        settle()
        check("somebody asks over and over and reads no answer, until the bus hears nothing more of the host -> the host comes to the bus anew, and a link asked of it then is opened at once",
              asks == "asks" and one.poll() is None and took is not None and took < 9 and soon < 3 and ended_with({"stdout": done_.stdout}, 0) and len(rig.with_url("host", link)) == 1
              and "the bus took nothing more on it" in open(log).read() and "it has been made again" in open(log).read(), (asks, one.poll(), took, soon, done_, open(log).read()[-900:]))
        one.kill()
        rig.stop(host)
        buses.stop()
        # Stopped in the middle of it.
        buses = Buses(rig, runtime("ends"))
        buses.say(session="52")
        host, log = rig.other_host("ends", buses)
        buses.until_owned_by(host.pid)
        env = strangers_env("ends-asker", buses, buses.runtime)
        crowds = [subprocess.Popen(crowd(20000, url("portal-ends-%d" % n)), env=env, stdout=subprocess.PIPE, text=True) for n in range(3)]
        rig.procs += crowds
        rig.wait_log(log, "too many links are asked for at once", 30, "the crowds")
        began = time.time()
        host.send_signal(signal.SIGTERM)
        try:
            code = host.wait(timeout=20)
        except subprocess.TimeoutExpired:
            code = "did not end"
        took = time.time() - began
        said_ = [of_a_crowd(one.communicate(timeout=60)[0]) or {} for one in crowds]
        check("a host stopped while sixty thousand links are asked of it -> it ends in time, and before it lets go of the name every request that it gave has its Response",
              code == 0 and took < 6 and all(one.get("left") == 0 and one["replied"] is None for one in said_) and sum(one["requests"] for one in said_) >= 16,
              (code, took, said_))
        rig.stop(host)
        buses.stop()
        # Somebody has it already.
        buses = Buses(rig, runtime("second"))
        buses.say(session="52")
        somebody = subprocess.Popen([sys.executable] + buses.theirs[1:])
        rig.procs.append(somebody)
        buses.until_owned_by(somebody.pid)
        # With none of PipeWire's programs to be found: nobody asks this one anything.
        host, log = rig.other_host("second", buses, {"PATH": rig.real_bin})
        time.sleep(1)
        check("somebody has the name before the host -> it is left to them, and the log says to whom",
              buses.owner() == somebody.pid and "(process %d) has %s" % (somebody.pid, PORTAL) in why(log), (buses.owner(), why(log)))
        somebody.terminate()
        took = buses.until_owned_by(host.pid)
        check("... and the host's when they go, told by the bus", took is not None and took < 1, took)
        time.sleep(1)
        # One link first, so that who reads whose it is has been there, and who closes what comes with a call.
        rig.run("linker", "at rest", asker + [url("at-rest")], env=buses.env())
        time.sleep(3)
        asked, before, all_before = buses.say(environment=[])["asked"], slept(host), waits_of(host)
        time.sleep(AT_REST)
        woken = {name: n - all_before.get(name, 0) for name, n in waits_of(host).items()}
        print("      (woken in %d seconds, of the threads of the portal, the notifications and the links: %s)" % (AT_REST, woken), flush=True)
        check("it then has the name, has opened a link, and nothing happens for ten seconds -> no thread of the portal's, the notifications' or the links' wakes, and nobody is asked anything",
              before is not None and slept(host) == before and {"portal", "notifications", "notifications-w", "spatiand-host-c"} <= set(woken) and not any(woken.values())
              and buses.say(environment=[])["asked"] == asked and buses.owner() == host.pid, (before, slept(host), woken, asked))

        # What the name costs the sound of the programs here: nothing.
        tune = os.path.join(work, "tune.wav")
        with wave.open(tune, "wb") as f:
            f.setnchannels(2), f.setsampwidth(2), f.setframerate(48000), f.writeframes(bytes(4 * 48000 * 5))

        def pipewire(where):
            """A real PipeWire and its pw-cat, with the settings they are installed with: what RTKit hears.
            The first asks for two threads of its own. pw-cat asks for the limits alone: its thread
            starts when a session manager links it, and none is run, as it would open this computer's
            own sound cards."""
            runtime_ = "/run/user/%d/pipewire-%s" % (rig.uid, where)
            env = dict(rig.base_env(os.path.join(work, "pipewire-" + where), runtime_), PIPEWIRE_DEBUG="mod.rt:4", **buses.env())
            buses.say()
            started = []
            with open(os.path.join(work, "pipewire-%s.log" % where), "w") as log:
                for argv in (["/usr/bin/pipewire"], ["/usr/bin/pw-cat", "--playback", tune]):
                    started.append(subprocess.Popen(argv, env=env, stdout=log, stderr=log))
                    rig.procs.append(started[-1])
                    for _ in range(50):
                        if os.path.exists(os.path.join(runtime_, "pipewire-0")):
                            break
                        time.sleep(0.1)
                time.sleep(2)
            heard = buses.say()
            for proc in reversed(started):
                rig.stop(proc)
            return heard, sorted([t["call"], *t["names"], t["priority"], t["limit"]] for t in heard["threads"])

        buses.say(rtkit="grants")
        through, by_host = pipewire("host")
        had = buses.owner() == host.pid
        rig.stop(host)
        buses.until_owned_by(None)
        straight, by_itself = pipewire("nobody")
        check("a real PipeWire and its pw-cat, where the host has the name and where nobody has -> RTKit hears of the same threads, with the same priorities and limits",
              had and buses.owner() is None and by_host == by_itself and [t[:2] for t in by_itself] == [["high priority", "pipewire"], ["realtime", "pipewire"]]
              and by_itself[1][3:] == [20, "200000"]  # RTKit's limits, held to: the settings say 88
              and through["limits"] == straight["limits"] == ["MaxRealtimePriority", "MinNiceLevel", "RTTimeUSecMax"] * 2
              and all(t["by"] == host.pid for t in through["threads"]) and all(t["by"] == t["process"] for t in straight["threads"]), (by_host, by_itself, through, straight))
        buses.stop()

    def flooded():
        """More asked of the host itself than anybody has to ask, over its own socket, by programs that read no
        answer. Its main loop, which sends the pictures, goes on as if nobody did."""
        buses = Buses(rig, "/run/user/%d/flooded" % rig.uid, theirs=False)
        # Its home, its log and all that it looks through for a browser on this computer's own disk or in its memory: the
        # rig's folder may be on another one, which answers when it likes.
        home = os.path.join(buses.runtime, "home")
        write(os.path.join(home, ".config", "spatiand-host", "apps.toml"),
              "".join('[[app]]\nid = "%s"\nname = "%s"\nexec = "/bin/sleep"\nargs = ["%s"]\n' % one for one in (("short", "Short", "0.01"), ("long", "Long", "600"), ("early", "Early", "600"), ("again", "Again", "600"))))
        host, log = rig.other_host("flooded", buses, dict(
            rig.base_env(home, buses.runtime), PATH="/usr/bin:/bin", XDG_DATA_DIRS="/usr/share", RUST_LOG="info,spatiand_host=debug", **buses.env()),
            log=os.path.join(home, "log"), memory=1 << 30)
        control = os.path.join(buses.runtime, "spatiand-host", "control")

        def turns(mark):
            return [float(ms) for ms in re.findall(r"the loop's longest turn: ([\d.]+) ms", open(log, errors="replace").read()[mark:])]

        def lines(mark):
            return [line for line in open(log, errors="replace").read()[mark:].splitlines() if re.match(r"\[\S+ +(INFO|WARN|ERROR) ", line)]

        def heartbeat():
            # (A host that does nothing says nothing: it is asked for something.)
            mark, until = rig.log_size(log), time.time() + 20
            while not turns(mark) and time.time() < until:
                rig.ask("list", control=control)
                time.sleep(0.02)

        def meanwhile(processes, callers, what, seconds=5, turn=50, wait=0.5, many=60):
            """While so many ask so: what somebody else waited for an answer at most, how long the loop's longest
            turn was, how much more the host has in memory and open, and how many lines it writes in its log."""
            if host.poll() is not None:
                return False, "the host has ended with %s" % host.returncode
            of = lambda name: int((re.search(name + r":\s+(\d+)", open("/proc/%d/status" % host.pid).read()) or [0, 0])[1])
            opened = lambda: len(os.listdir("/proc/%d/fd" % host.pid))
            heartbeat()
            mark, before, had, waits, until = rig.log_size(log), of("VmRSS"), opened(), [], time.time() + seconds
            flood = [subprocess.Popen([sys.executable, "-I", os.path.join(work, "flood.py"), control, str(seconds), str(callers), what]) for _ in range(processes)]
            rig.procs += flood
            memory = most = 0
            while time.time() < until:
                began, answer = time.time(), rig.ask("list", control=control)
                waits.append(time.time() - began if answer == "end" else 99)
                memory, most = max(memory, of("VmRSS") - before), max(most, opened() - had)
                time.sleep(0.005)
            for one in flood:
                one.wait(timeout=20)
            heartbeat()
            longest = max(turns(mark), default=999)
            said_ = {"asked": len(waits), "the longest wait": round(max(waits), 3), "the loop's longest turn, ms": longest,
                     "more memory, MiB": round(memory / 1024, 1), "more open": most, "lines in its log": len(lines(mark))}
            print("      %d x %d %r: %s" % (processes, callers, what[:20], said_))
            return max(waits) < wait and longest < turn and memory < 64 << 10 and most < 100 and len(lines(mark)) < many, (said_, lines(mark)[:3])
        quiet = meanwhile(0, 0, "")
        check("nobody asks the host itself for more than there is to ask -> how it is then", quiet[0], quiet)
        for what, of in (("link a https://a.example/%s\\n" % SECRET, "for a link"), ("list\\n", "for a list"), ("running\\n", "for what runs here"),
                         ("type 1 aaaaaaaa\\n", "for keys to be pressed"), ("launch none\\n", "for an application that there is not"),
                         ("offer MUCH\\n", "for a long text to be held"), ("clipboard\\n", "for the clipboard"), ("close x\\n", "for nothing that there is"),
                         ("MUCH", "for something without an end"), ("silent", "for nothing, and stay")):
            check("twenty who ask %s, over and over, and read no answer -> somebody else is answered at once, the loop's turns are as short, and neither the host nor its log is much larger" % of,
                  *meanwhile(4, 5, what))
        for what, of in (("link a https://a.example/%s\\n" % SECRET, "for a link"), ("pair\\n", "to pair"), ("clipboard\\n", "for the clipboard"),
                         ("offer some text\\n", "for a text to be held"), ("launch long\\n", "for an application that runs already")):
            check("... who ask %s, read the answer, go, and come again -> the same" % of, *meanwhile(4, 5, "brief " + what))
        rig.ask("kill long", control=control)
        check("... and to start an application and to end it, whose sound has to have the time to be there first",
              *meanwhile(4, 5, "launch short\\nkill short\\n", many=200))
        # What comes of a start is said when it has come, to each who asked, and there is one of it.
        def all_at_once(*lines):
            said_, asking = {}, []
            for n, line in enumerate(lines):
                asking.append(threading.Thread(target=lambda n=n, line=line: said_.update({n: rig.ask(line, control=control)})))
                asking[-1].start()
                time.sleep(0.03)
            for one in asking:
                one.join()
            return [said_[n] for n in range(len(lines))]
        # Of one that has not been started before: its sound is made for it, and it is started once that has had the time
        # to be there. It is kept, so the next start is at once.
        got = all_at_once("launch early", "kill early")
        running = rig.ask("running", control=control)
        check("an application that is ended before it has started -> it is not started, and whoever asked for it is told so",
              got == ["failed early was ended before it had started", "done"] and "early" not in running, (got, running))
        got = all_at_once("launch again", "kill again", "launch again")
        running = rig.ask("running", control=control)
        check("... and asked for again meanwhile -> it is, once",
              got == ["launched again", "done", "launched again"] and len([line for line in running.splitlines() if " again " in line]) == 1, (got, running))
        rig.ask("kill again", control=control)
        got = [rig.ask(line, control=control) for line in ("launch long", "kill long")]
        until = time.time() + 5
        while "long" in rig.ask("running", control=control) and time.time() < until:
            time.sleep(0.02)
        got += [rig.ask(line, control=control) for line in ("kill long", "launch none")]
        check("... and one that runs, one that has been ended, and one that there is not -> each is said as before",
              got == ["launched long", "done", "failed long is not running", "failed none is not in the catalogue"], got)
        # More of them than there may be, by eight programs. Sixty-four are served, and sixteen may be on their way out.
        opened, answered = lambda: len(os.listdir("/proc/%d/fd" % host.pid)), lambda: rig.ask("list", control=control) == "end"
        had, most, until = opened(), 0, time.time() + 3
        many = [subprocess.Popen([sys.executable, "-I", os.path.join(work, "flood.py"), control, "3", "16", "silent"]) for _ in range(8)]
        while time.time() < until:
            most = max(most, opened() - had)
            time.sleep(0.01)
        for one in many:
            one.wait(timeout=20)
        check("a hundred and twenty-eight who ask for nothing, and stay -> only so many are let in, and when they have gone somebody else is answered",
              32 < most < 84 and answered(), most)
        # The host can open nothing more: whoever connects then waits until it can.
        spent = lambda: sum(map(int, open("/proc/%d/stat" % host.pid).read().rpartition(")")[2].split()[11:13])) / os.sysconf("SC_CLK_TCK")
        limits = resource.prlimit(host.pid, resource.RLIMIT_NOFILE)
        resource.prlimit(host.pid, resource.RLIMIT_NOFILE, (3, limits[1]))
        answered()  # (one more, for which it had the room already as it began to wait for it)
        got, before = [], spent()
        asks = threading.Thread(target=lambda: got.append(answered()))
        asks.start()
        time.sleep(2)
        early, busy = list(got), spent() - before
        resource.prlimit(host.pid, resource.RLIMIT_NOFILE, limits)
        asks.join(timeout=10)
        check("the host can open nothing more -> whoever asks is answered when it can again, and it does not wear itself out until then",
              early == [] and got == [True] and busy < 1, (early, got, busy))
        check("the log of that host names no link whole", SECRET not in open(log, errors="replace").read() and "https://a.example here" in open(log, errors="replace").read())
        rig.stop(host)
        buses.stop()

    def with_a_device():
        """The portal's cases with the room attached: the same links as `xdg-open`'s, asked this way."""
        time.sleep(11)  # what went before is out of the count
        link = url("portal-gdbus")
        crosses("gdbus call of the portal's OpenURI -> the device", link, gdbus("org.freedesktop.portal.OpenURI.OpenURI", "", link, "{}"))
        # GIO asks the portal only for what no application here opens: it is shown none.
        link, nothing = url("portal-gio"), os.path.join(work, "nothing")
        crosses("gio open, asking the portal as in a sandbox and waiting for its Response -> the device", link, ["/usr/bin/gio", "open", link],
                env={"GIO_USE_PORTALS": "1", "XDG_DATA_DIRS": nothing, "XDG_DATA_HOME": nothing, "XDG_CONFIG_DIRS": nothing, "XDG_CONFIG_HOME": nothing})
        link = url("portal-xdg-open")
        crosses("the system's own xdg-open, as in a Flatpak -> the device", link, ["/usr/bin/xdg-open", link], env=flatpak)
        crosses("a client that waits: its request's object first, where it listened, then the Response -> the device", url("portal-client"), by_portal=True)
        time.sleep(4)
        rig.run("linker", "sign-in listener", [sys.executable, "-I", os.path.join(work, "signin.py"), str(SIGN_IN_PORTAL), rig.records], background=True)
        time.sleep(1)
        link = "https://login.example.com/authorize?code=%s&redirect_uri=http%%3A%%2F%%2Flocalhost%%3A%d%%2Fportal" % (SECRET, SIGN_IN_PORTAL)
        crosses("a sign-in with a way back to localhost:PORT, asked of the portal -> the device", link, by_portal=True)
        got = rig.device.ask(op="run", argv=[sys.executable, "-I", "-c", "import sys, urllib.request; print(urllib.request.urlopen(sys.argv[1], timeout=10).read().decode())",
                                             "http://localhost:%d/portal?code=%s" % (SIGN_IN_PORTAL, SECRET)])
        check("... and its way back carries what the device's browser loads there to the application",
              got["rc"] == 0 and got["stdout"].strip() == "signed in: /portal?code=" + SECRET, got)

        # Whose it is.
        records = stays("an entry with SPATIAND_LINKS=here, asking the portal -> the host's own opener", url("portal-keeper"), app="keeper", by_portal=True)
        check("... as that entry's", records and records[0]["app"] == "keeper" and records[0]["browser"] == rig.made_up_browser, records)
        crosses("asked for by a process with none of the host's variables, a child of the application's -> the device, by its parents", url("portal-child"),
                ["/usr/bin/env", "-i", "DBUS_SESSION_BUS_ADDRESS=" + rig.buses.session] + asker + [url("portal-child")])
        link = url("portal-orphan")
        crosses("asked for by a process that has left its parents -> the device, by its launch's key", link,
                ["setsid", "-f", "sh", "-c", 'sleep 0.5; exec "$@"', "sh"] + gdbus("org.freedesktop.portal.OpenURI.OpenURI", "", link, "{}"))
        crosses("asked for as a Flatpak's is, by a proxy that has left its parents -> the device", url("portal-boxed"), app="boxed-proxy", by_portal=True)
        # Kept here, for one whose own process no longer has the environment it was started with.
        records = stays("a link to this computer, asked for as a Flatpak's is -> the host's own opener, in the environment that was started with",
                        "http://localhost:8125/cb?code=" + SECRET, app="boxed-proxy", by_portal=True)
        inside_ = rig.app_env("boxed")
        check("... which its process does not have", records and records[0]["app"] == "boxed" and "SPATIAND_REMOTE_APP" not in inside_ and "PATH" not in inside_, inside_)
        stays("a link over 2048 bytes, asked of the portal -> the host", url("portal-long", "&pad=" + "a" * 2100), by_portal=True)

        # Round and round.
        records = stays("asked by what the host's own opener started, which its turn says -> never the device: the host's own opener again",
                        url("portal-turned"), env={"SPATIAND_LINKS_TURN": "1"}, by_portal=True)
        check("... with the turn counted on", records and records[0]["turn"] == "2", records)
        nowhere("... and the third time round -> a Response that it did not open, and nothing opened", url("portal-thrice"), env={"SPATIAND_LINKS_TURN": "3"})
        link = "http://localhost:8126/loop?code=" + SECRET
        done_ = rig.run("linker", "loop", asker + [link], env=None)
        settle(3)
        records = sorted(rig.with_url("host", link), key=lambda r: r["at"])
        check("the host's own opener asks the portal in its turn, every time -> handed on three times, and there it ends",
              ended_with(done_, 0) and [r["turn"] for r in records] == ["1", "2", "3"] and not rig.with_url("device", link)
              and "portal: http://localhost:8126 came back here 3 times through this computer's own opener; not opened" in open(rig.host_log).read(), (done_, records))
        stays("a page kept on the host -> the host's own opener, and its browser", "http://localhost:8127/write-to-us?code=" + SECRET, by_portal=True)
        records, written = rig.with_url("host", "mailto:us@example.com?from=page"), os.path.join(rig.records, "written")
        said_ = open(written).read() if os.path.exists(written) else ""
        check("... which asks the portal for an address to write to -> handed on in its turn, and a Response that it opened",
              len(records) == 1 and records[0]["turn"] == "2" and records[0]["app"] == "linker" and ended_with({"stdout": said_}, 0), (records, said_))

        time.sleep(11)
        links_ = [url("portal-burst-%02d" % n) for n in range(20)]
        script = " ".join("%s '%s' > /dev/null &" % (" ".join(asker), l) for l in links_) + " wait"
        done_ = rig.run("linker", "twenty", ["sh", "-c", script], timeout=60)
        settle(5)
        went = {kind: [len(rig.with_url(kind, l)) for l in links_] for kind in ("device", "host", "browser")}
        check("twenty links at once, asked of the portal -> five to the device, fifteen kept, none lost, none twice",
              done_["rc"] == 0 and sum(went["device"]) == 5 and all(d + h == 1 for d, h in zip(went["device"], went["host"])) and went["browser"] == went["host"],
              {kind: sum(n) for kind, n in went.items()})

    def window_shows(title):
        """The host's line of this window once it lists it, and how long it took to say each list till then."""
        waits, until = [], time.time() + 8
        while time.time() < until:
            began, listed = time.time(), rig.ask("list")
            waits.append(time.time() - began)
            line = next((line for line in listed.splitlines() if title in line.split()), None)
            if line:
                return line, waits
            time.sleep(0.02)
        return None, waits

    def another_host():
        """A second host of the same user's, and an application of its own by the name of one of the first's: it says
        that name, and has a key of its launch, as the first's own have. Neither host takes it for the other's."""
        theirs, runtime = os.path.join(work, "theirs"), "/run/user/%d/another" % rig.uid
        write(os.path.join(work, "other-another", ".config", "spatiand-host", "apps.toml"),
              '[[app]]\nid = "linker"\nname = "Linker"\nexec = "%s"\nargs = ["-I", "%s", "%s"]\n' % (sys.executable, os.path.join(work, "app.py"), theirs))
        buses = Buses(rig, runtime, theirs=False)
        host, _ = rig.other_host("another", buses)
        control = os.path.join(runtime, "spatiand-host", "control")

        def runs(at):
            """What runs for the applications of this host, by its own word: whose each process is."""
            said_ = rig.ask("running", wait=20, control=at).splitlines()
            return {int(line.split()[1]): line.split()[2] for line in said_ if line.startswith("program ")}
        launched, until = rig.ask("launch linker", control=control), time.time() + 20
        while not os.path.exists(os.path.join(theirs, "ready")) and time.time() < until:
            time.sleep(0.05)
        # One below it, and one that has left it, which has its key alone.
        rig.run("theirs", "one below it", ["sleep", "61.5"], background=True)
        rig.run("theirs", "one that leaves", ["sh", "-c", "setsid -f sleep 62.5 > /dev/null 2>&1"])
        its = {int(pid) for pid in subprocess.run(["pgrep", "-f", "app.py %s$|^sleep 6[12][.]5$" % theirs], capture_output=True, text=True).stdout.split()}
        there, here = runs(control), runs(rig.control)
        check("an application of a second host of the same user's, by the name of one here -> what runs of it is that host's, and nothing of it this one's, nor the other way round",
              launched == "launched linker" and len(its) == 3 and set(there) == its and set(there.values()) == {"linker"}
              and "linker" in here.values() and not its & set(here), (launched, its, there, here))
        shown = {name: rig.app_env("linker")[name] for name in ("XDG_RUNTIME_DIR", "WAYLAND_DISPLAY", "DISPLAY")}
        rig.run("theirs", "window", window_client + ["theirwin", "300", "200", "8"], env=shown, background=True)
        lines = [window_shows("theirwin")[0]]
        if shutil.which("xmessage"):
            rig.run("theirs", "window", ["xmessage", "-title", "theirxwin", "-timeout", "8", "x"], env=shown, background=True)
            lines.append(window_shows("theirxwin")[0])
        else:
            print("(no xmessage here: a window of X11 is not tried)")
        check("... a window that it opens at this host -> nobody's here", all(line and line.split()[2] == "unknown" for line in lines), lines)
        link = url("portal-anothers")
        done_ = rig.run("theirs", "link", asker + [link], env={"DBUS_SESSION_BUS_ADDRESS": rig.buses.session})
        settle()
        check("... a link that it asks this host for -> nobody's: the host's own opener, in the host's own environment", ended_with(done_, 0) and by_the_hosts_own(link),
              (done_, rig.with_url("host", link)))
        rig.ask("kill linker", control=control)
        rig.stop(host)
        buses.stop()

    def locked():
        """Programs whose memory nobody can read, as they have it locked (`NeverWrittenBack`): one of linker's
        that asks the portal, one that has a window, and a stranger with a window. With nobody attached."""
        page = lambda name: os.path.join(run, "never", name)
        rig.buses.until_owned_by(rig.host.pid)
        display = rig.app_env("linker")

        def is_locked(name):
            """The number of the program that has locked its memory with this page, once it waits."""
            waits = 0
            for _ in range(200):
                try:
                    pid = open(os.path.join(display["XDG_RUNTIME_DIR"], name + ".locked")).read()
                    waits = waits + 1 if open("/proc/%s/stat" % pid).read().rsplit(")", 1)[1].split()[0] == "D" else 0
                except OSError:
                    pass  # not yet
                if waits == 10:
                    return pid
                time.sleep(0.05)

        link = url("portal-locked")
        out, began = in_background("linker", "locked-asks", asker + [link, "mine_1", page("asks")]), time.time()
        asks = is_locked("asks")
        pings = subprocess.Popen([sys.executable, "-I", os.path.join(work, "pings.py"), "3"], env=strangers_env("pings"), stdout=subprocess.PIPE, text=True)
        while not open(out).read() and time.time() < began + 12:
            time.sleep(0.05)
        took = time.time() - began
        settle()
        records = rig.with_url("host", link)
        check("asked for by a program that lets nobody read its memory -> its application's all the same, by what it descends from, and soon",
              asks and ended_with({"stdout": open(out).read()}, 0) and took < 4 and [r["app"] for r in records] == ["linker"], (asks, open(out).read(), took, records))
        waits = json.loads(pings.communicate(timeout=20)[0])
        check("... while it is waited for, whoever else calls is answered as soon as ever", len(waits) > 100 and max(waits) < 0.1, (len(waits), max(waits)))
        stays("... and the next link of linker's is opened as ever", url("portal-after-the-locked"), by_portal=True)
        rig.run("linker", "locked-window", [sys.executable, "-I", os.path.join(work, "locked.py"), page("window")] + window_client + ["lockedwin", "300", "200", "8"], background=True)
        shows, (line, waits) = is_locked("window"), window_shows("lockedwin")
        check("a window of such a one -> its application's too, and the host goes on answering what else it is asked",
              shows and line and line.split()[2] == "linker" and max(waits) < 0.2, (shows, line, max(waits)))
        stranger = subprocess.Popen([sys.executable, "-I", os.path.join(work, "locked.py"), page("stranger")] + window_client + ["strangewin", "300", "200", "8"],
                                    env=dict(strangers_env("locked"), WAYLAND_DISPLAY=display["WAYLAND_DISPLAY"]))
        rig.procs.append(stranger)
        began, (line, waits) = time.time(), window_shows("strangewin")
        check("... a window of a stranger that is such a one -> nobody's, once it is given up, which nobody waits for: neither the main loop nor whoever asks it something",
              is_locked("stranger") == str(stranger.pid) and line and line.split()[2] == "unknown" and max(waits) < 0.2, (line, time.time() - began, len(waits), max(waits)))
        began, running = time.time(), rig.ask("running", wait=20).splitlines()
        check("... and both are named when somebody asks what runs here", all(any(line.startswith("program %s linker " % pid) for line in running) for pid in (asks, shows)),
              (asks, shows, time.time() - began, running))
        os.path.exists(page("let-go"))
        for _ in range(50):
            if not any(title in rig.ask("list") for title in ("lockedwin", "strangewin")):
                break
            time.sleep(0.1)

    def strangers():
        """Programs that no host started, with the room attached: what they may have opened, and what they
        cannot pass themselves off as."""
        env, linker = strangers_env(), rig.app_env("linker")

        def asks(argv, env=env):
            done_ = subprocess.run(argv, env=env, capture_output=True, text=True, timeout=60)
            settle()
            return {"rc": done_.returncode, "stdout": done_.stdout, "stderr": done_.stderr[-900:]}

        def since(mark):
            return open(rig.host_log, errors="replace").read()[mark:]

        time.sleep(4)  # what went before is out of the count
        mark, link = rig.log_size(rig.host_log), url("portal-stranger")
        done_ = asks(asker + [link])
        check("asked for by a program that is no application of the host's -> never the device: the host's own opener, in the host's own environment, the log saying so",
              ended_with(done_, 0) and by_the_hosts_own(link) and "https://example.com was asked for by a program that is no application of this host's" in since(mark),
              (done_, rig.with_url("host", link), since(mark)))
        # All that linker was told but its key, and an opener to be run for the computer's own.
        forged = dict(linker, SPATIAND_REMOTE_KEY=secrets.token_hex(16), LD_PRELOAD=os.path.join(work, "forged.so"), PATH=rig.forged_bin + ":" + linker["PATH"])
        link = url("portal-forged")
        done_ = asks(asker + [link], forged)
        check("... which says that it is linker, and has an xdg-open and a library of its own for the host to run -> the same, and neither is run",
              ended_with(done_, 0) and by_the_hosts_own(link), (done_, rig.with_url("host", link), rig.with_url("device", link), rig.seen("forged")))
        link = url("portal-forger")
        linkers = subprocess.run(["pgrep", "-f", "app.py %s$" % os.path.join(work, "linker")], capture_output=True, text=True).stdout.split()
        done_ = asks([sys.executable, "-I", os.path.join(work, "forger.py"), link, linkers[0]])
        check("... which answers what the host asks the bus about it, before the bus does: that linker asks -> the same",
              done_["rc"] == 0 and by_the_hosts_own(link), (done_, rig.with_url("host", link), rig.with_url("device", link)))
        # Its maker has linker's key, and has ended; so what is asked on it can be anybody's.
        link = url("portal-heir")
        done_ = rig.run("linker", "heir", ["setsid", "-f"] + asker + [link, "mine_1", "heir"])
        settle()
        check("asked for on a connection whose own process has ended -> nobody's, and so the same", ended_with(done_, 0) and by_the_hosts_own(link),
              (done_, rig.with_url("host", link), rig.with_url("device", link)))
        mark, link = rig.log_size(rig.host_log), "steam://%s/run" % SECRET
        done_ = asks(asker + [link])
        check("an address that a desktop's portal would ask somebody about first -> a Response that it did not open, no opener run, and the log names its kind alone",
              ended_with(done_, 2) and not rig.with_url("host", link) and "a steam: address was asked for by a program that is no application of this host's, and is not opened" in since(mark),
              (done_, rig.with_url("host", link), since(mark)))
        stays("... and asked for by linker -> the host's own opener, as `xdg-open` of it", "steam://linkers-own/%s" % SECRET, by_portal=True, browser=False)
        mark = rig.log_size(rig.host_log)
        fails = lambda who: "mailto:opener-fails-for-%s@example.com?body=%s" % (who, SECRET)
        answers_ = [rig.run("linker", "opener-fails", asker + [fails("linker")]), asks(asker + [fails("nobody")])]
        ended = [line for line in since(mark).splitlines() if "ended with exit status: 4" in line]
        check("what the host's own opener was given and fails at -> the host's log says how it ended, for linker and for a program that is no application of the host's",
              all(ended_with(answer, 0) for answer in answers_) and len(ended) == 2 and "linker's link here" in ended[0]
              and "for a program that is no application of this host's" in ended[1], (answers_, since(mark)))
        # By the opener, which asks the host over its own socket and says for whom.
        mark, link = rig.log_size(rig.host_log), url("opener-stranger")
        told = {k: v for k, v in linker.items() if k != "SPATIAND_REMOTE_KEY"}
        done_ = asks(["xdg-open", link], told)
        check("the opener run by a program that says it is linker, without its key -> not the device: the host's own opener, by the opener itself",
              done_["rc"] == 0 and len(rig.with_url("host", link)) == 1 and not rig.with_url("device", link)
              and "a program that calls itself linker opens a link to https://example.com here: it is no application of this host's" in since(mark),
              (done_, rig.with_url("host", link), rig.with_url("device", link), since(mark)))
        crosses("... and by one that has left its parents and has a key -> the device", url("opener-launched"), app="launched")
        time.sleep(11)
        mark, link = rig.log_size(rig.host_log), url("portal-strangers")
        said_ = of_a_crowd(asks(crowd(12, link))["stdout"]) or {}
        went = by_address(link)
        check("twelve links at once of a program that is no application of the host's -> five are opened, here, and seven are not",
              said_.get("requests") == 12 and said_["ended"] == {"0": 5, "2": 7} and len(went) == 5 and set(went.values()) == {1}
              and not [r for r in rig.seen("device") if r["argv"] and r["argv"][0].startswith(link)], (said_, went, since(mark)))

    room = None
    try:
        if wanted("pair"):
            pairs = [rig.programs["spatiand-host"], "--pair", "--port", str(PORT)]
            began = time.time()
            try:
                done_ = subprocess.run(pairs, env=rig.host_env, capture_output=True, text=True, timeout=10)
                said_ = (done_.returncode, done_.stderr.strip())
            except subprocess.TimeoutExpired as e:
                said_ = (None, (e.stdout or b"").decode())
            check("`--pair` where no host runs -> it says so and ends, and is no host itself, which would have the port",
                  said_[0] == 1 and said_[1].startswith("No host is running here") and time.time() - began < 5, said_)
        rig.start_host()
        if wanted("pair"):
            mark = rig.log_size(rig.host_log)
            terminal = subprocess.Popen(pairs, env=rig.host_env, stdout=subprocess.PIPE, text=True)
            rig.procs.append(terminal)
            shown = [terminal.stdout.readline().strip() for _ in range(4)][-1]
            terminal.terminate()
            rig.wait_log(rig.host_log, "the terminal that asked to pair went away; pairing closed", 10, "the pairing to be closed", mark)
            check("... and where one runs -> its code, until the terminal goes", re.fullmatch(r"On the device, type the code  \d{3} ?\d{3}", shown) is not None, shown)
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
            if shutil.which("Xwayland") and shutil.which("xclock"):
                rig.run("launched", "x window", ["xclock", "-title", "lonexwin"], background=True)
                for _ in range(100):
                    listed = rig.ask("list")
                    if "lonexwin" in listed:
                        break
                    time.sleep(0.1)
                check("... and so is one of an X11 program's of it", any(line.split()[2:] == ["launched", "lonexwin"] for line in listed.splitlines()), listed)

        if wanted("no session"):
            # Nobody attached yet.
            records = stays("no session attached: xdg-open of a link -> the host's own opener", url("no-session"))
            check("what the host's opener was given is the environment as it was (PATH, BROWSER, XDG_DATA_DIRS, a turn)",
                  records and records[0]["turn"] == "1" and records[0]["browser"] == rig.made_up_browser
                  and bin_ not in records[0]["path"] and share not in (records[0]["data_dirs"] or "") and records[0]["socket"] is None,
                  records)

        if wanted("portal"):
            with_no_session()
        if wanted("portal, x servers"):
            x_servers()
        if wanted("portal, login screens"):
            login_screens()
        if wanted("portal, notified"):
            notified()
        if wanted("portal"):
            pressed()
            gone_for_a_moment()
        if wanted("portal, other hosts"):
            mark = rig.log_size(rig.host_log)
            other_hosts()
            check("each of those hosts had displays of its own, which are no desktop's -> the first host had the name all along",
                  rig.buses.owner() == rig.host.pid and "links asked of the desktop portal here" not in open(rig.host_log, errors="replace").read()[mark:],
                  open(rig.host_log, errors="replace").read()[mark:])

        if wanted("flooded"):
            flooded()

        if wanted("another host"):
            another_host()

        if wanted("memory locked"):
            if os.path.isdir(os.path.join(run, "never")):
                locked()
            else:
                print("(no fusermount3 here: a program whose memory nobody can read is not tried)")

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
        if wanted("portal"):
            with_a_device()
            strangers()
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

        # From here on the end of the session is looked for: the snapshot room takes it over, and ends by itself.
        mark = rig.log_size(rig.host_log)
        if wanted("row"):
            # The row, in the snapshot room, which opens a window's menu and presses its rows as a
            # buddy would (tools/window-menu-e2e.py): a window of linker's, one of keeper's and one of
            # boxed's on the host, and one of the room's own.
            time.sleep(11)
            if not os.path.exists(os.path.join(work, "boxed", "ready")):
                rig.launch("boxed")
            # Inside, where the display is all it is told of the host's.
            shown = {k: v for k, v in rig.app_env("boxed-proxy").items() if k in ("WAYLAND_DISPLAY", "XDG_RUNTIME_DIR", "PATH", "HOME")}
            # One after the other: in the room each stands in front of those before it.
            for app, title, size, inside_env in (("linker", "linkwin", ["480", "300", "120"], None),
                                                 ("keeper", "keepwin", ["420", "280", "60"], None),
                                                 ("boxed", "boxwin", ["440", "260", "180"], shown)):
                rig.run(app, "window", window_client + [title] + size, env=inside_env, background=True)
                for _ in range(100):
                    if title in rig.ask("list"):
                        break
                    time.sleep(0.2)
            pictures = {name: os.path.join(work, "menu-%s.png" % name) for name in ("row", "after", "keeper", "local", "boxed")}
            # The room's own window, boxed's -- its row pressed -- and keeper's each looked at and put
            # away (Hide, the second row) so as not to stand in front of the next; then linker's, whose
            # row is pressed.
            steps = ["wait:2",
                     "window:localwin", "head:0,0", "wait:1", "roombar:more", "roomclick", "wait:1", "roomrow:0", "view:%s" % pictures["local"],
                     "roomrow:1", "roomclick", "wait:2",
                     "window:boxwin", "roombar:more", "roomclick", "wait:1", "view:%s" % pictures["boxed"], "roomrow:4", "roomclick", "wait:4",
                     "roombar:more", "roomclick", "wait:1", "roomrow:1", "roomclick", "wait:2",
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
            boxed_link = url("row-boxed")
            done_ = rig.run("boxed-proxy", "row", asker + [boxed_link])
            link = url("row")
            crosses("a link of linker's, while the snapshot room is attached -> the device", link)
            check("... and one of boxed's, asked of the portal by its proxy", ended_with(done_, 0) and len(rig.with_url("device", boxed_link)) == 1, done_)
            ended = rig.device.ask(op="wait", name="menu", timeout=180)["rc"]
            rows = rows_said(menu_log)
            linker = [r for of, r in rows if of and "linkwin" in of]
            boxed = [r for of, r in rows if of and "boxwin" in of]
            others = [r for of, r in rows if not of or not ("linkwin" in of or "boxwin" in of)]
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
            from_host = rig.with_url("host", boxed_link)
            check("boxed's row pressed -> the host's own opener ran with its link, in the environment boxed was started with, which its process no longer has; and the row is gone",
                  len(boxed) == 2 and boxed[0][-1] == "Open link on computer" and "Open link on computer" not in boxed[1]
                  and len(from_host) == 1 and from_host[0]["links"] == "here" and from_host[0]["app"] == "boxed" and from_host[0]["browser"] == rig.made_up_browser
                  and "boxed opens a link to https://example.com here, as the session asked" in open(rig.host_log).read()[mark:], (boxed, from_host))
            if os.path.exists(pictures["row"]):
                shutil.copy(pictures["row"], KEEP_PICTURE)
                print("      the menu with its row:", KEEP_PICTURE, flush=True)
        rig.stop_room(room)
        room = None
        rig.has_left("the end of its session", mark)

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
            had, lost = url("had"), [url("lost"), url("lost-launched"), url("lost-portal")]
            crosses("a link of a device's that has it, before it goes out of reach", had)
            next(device)
            mark = rig.log_size(rig.host_log)
            rig.run("linker", "lost", ["xdg-open", lost[0]])
            rig.run("launched", "lost", ["xdg-open", lost[1]])
            done_ = rig.run("linker", "lost portal", asker + [lost[2]])
            settle()
            sent = open(rig.host_log).read()[mark:].count(": sent to the session, for SpatiMesh")
            before = [places(link) for link in lost]
            for _ in range(300):
                if open(rig.host_log).read()[mark:].count("never said that it had it") == 3:
                    break
                time.sleep(0.1)
            settle()
            after = [places(link) for link in lost]
            check("links sent to a device that had gone without a word -> opened on the host once it knows, each once",
                  sent == 3 and before == [in_no_place] * 3 and after == [on_the_host] * 3, {"sent": sent, "before": before, "after": after})
            check("... each in its application's environment, one of them of an application that has ended itself",
                  [[(r["links"], r["app"]) for r in rig.with_url("host", link)] for link in lost] == [[("here", "linker")], [("here", "launched")], [("here", "linker")]],
                  [rig.with_url("host", link) for link in lost])
            check("... and the one asked of the portal had its Response as it was sent, long before that", ended_with(done_, 0) and done_["seconds"] < 1, done_)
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
            # (The probe writes no link whole: by its host and its length.)
            rig.wait_log(os.path.join(work, "probe.log"), "https://example.com (%d bytes)" % len(link), 10, "the link at the older device")
            rig.stop_room(probe)
            rig.has_left("the end of the older device's session", mark)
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

            none = b"settings end\n"
            window, program = b"window 3 linker a page\n", b"program 7 linker python3\n"
            for name, answer, closes, restarted in [
                    ("says that nothing is open -> restarted", none + b"end\nend\n", False, True),
                    ("has a window open -> not restarted", none + window + b"end\n" + program + b"end\n", False, False),
                    ("has a machine's settings go by -> not restarted", b"settings 12 3f9a1c20 a phone\n" + none + b"end\nend\n", False, False),
                    ("does not answer to the end -> not restarted", none + b"end\n" + program, False, False),
                    ("closes before it has answered -> not restarted", none + b"end\n", True, False),
                    ("was built before it could say whose settings go by -> not restarted", b"end\nend\n", False, False),
                    ("was built before it could say what runs without a window -> not restarted", b"end\n", False, False)]:
                threading.Thread(target=answered, args=(answer, closes), daemon=True).start()
                got = install_script(runtime)
                check("the install script, of a running host that " + name, got["restarted"] == restarted, got)

        if wanted("host gone"):
            time.sleep(1)
            link = url("portal-host-ends")
            out = in_background("linker", "ends", crowd(16, link))
            rig.wait_log(out, "asked", 30, "the crowd")
            rig.stop(rig.host)
            rig.wait_log(out, "{", 60, "the crowd's end")
            settle()
            said_, went = of_a_crowd(open(out).read()) or {}, by_address(link)
            check("the host stopped while sixteen links asked of the portal wait to be opened -> each has its Response before the name goes: those opened, and the rest that they were not",
                  said_.get("requests") == 16 and not said_["left"] and not said_["waiting"] and sum(said_["ended"].values()) == 16
                  and said_["ended"].get("2", 0) > 0 and len(went) == said_["ended"].get("0", 0), (said_, went))
            link = url("host-gone")
            done_ = rig.run("linker", "host-gone", ["xdg-open", link])
            settle()
            # (Refused, it has waited for nobody. How long all of it takes is the share's business too.)
            check("the opener asked with the host stopped -> the host's own opener, at once",
                  done_["rc"] == 0 and "no host answered (Connection refused" in done_["stderr"] and len(rig.with_url("host", link)) == 1, done_)
            # linker goes on, and its key was that run's of the host.
            rig.start_host()
            rig.buses.until_owned_by(rig.host.pid)
            mark, link = rig.log_size(rig.host_log), url("portal-earlier-run")
            done_ = rig.run("linker", "earlier run", asker + [link])
            settle()
            check("the host started again, and a link asked for by an application of its last run -> as by any other program that it did not start",
                  ended_with(done_, 0) and by_the_hosts_own(link) and "was asked for by a program that is no application of this host's" in open(rig.host_log).read()[mark:],
                  (done_, rig.with_url("host", link), open(rig.host_log).read()[mark:]))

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
            # From when it knows of it: for as long as this device is here its main loop looks through the settings
            # once a second, and on the share that took more than four seconds once.
            mark = rig.log_size(rig.host_log)
            rig.host.terminate()
            rig.wait_log(rig.host_log, "asked to stop", 30, "the host's end", mark)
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
            # All that the host waits for at its end: a device that does not hang up when it is told (probe-session, as
            # one built before there was the word), and a bus that stands still.
            rig.start_host()
            rig.launch_again("linker")
            mark = rig.log_size(rig.host_log)
            probe = rig.start_probe("--links")
            rig.wait_log(rig.host_log, "the session opens links: those the applications here open go to it", 30, "the probe session", mark)
            rig.buses.until_owned_by(rig.host.pid)
            rig.buses.procs["bus"].send_signal(signal.SIGSTOP)
            link, asked = url("host-stopping"), time.time()
            rig.host.terminate()
            time.sleep(0.3)
            done_ = rig.run("linker", "host-stopping", ["xdg-open", link])
            meanwhile = rig.host.poll() is None
            rig.host.wait(timeout=20)
            took = time.time() - asked
            rig.buses.procs["bus"].send_signal(signal.SIGCONT)
            check("a host stopped with a device that does not hang up and a bus that stands still -> it waits for both at once",
                  4.5 < took < 5.8, round(took, 1))
            check("... and a link that an application opens meanwhile -> opened on the host, without waiting for that",
                  meanwhile and done_["rc"] == 0 and "the host hung up without an answer" in done_["stderr"] and places(link) == on_the_host, (meanwhile, done_, places(link)))
            rig.stop_room(probe)

        # Over the whole run, sessions that ended with links they had among it.
        both = {link for r in rig.seen("device") for link in r["argv"] if "://" in link and rig.with_url("host", link)}
        check("no link was opened on the device and on the host, but the two whose row was pressed", both <= {url("row"), url("row-boxed")}, both)
        logs = [rig.host_log] + list(rig.rooms.values())
        check("no log carries a link whole", not any(SECRET in open(l, errors="replace").read() for l in logs),
              [l for l in logs if SECRET in open(l, errors="replace").read()])
        keys = {app: rig.app_env(app).get("SPATIAND_REMOTE_KEY", "") for app in ("linker", "keeper", "plain", "launched")}
        check("... nor the key of a launch, of which each has its own", len(set(keys.values())) == len(keys) and all(len(key) == 32 for key in keys.values())
              and not any(key in open(l, errors="replace").read() for l in logs for key in keys.values()), sorted(map(len, keys.values())))
    finally:
        os.path.exists(os.path.join(run, "never", "let-go"))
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
    if args and args[0] in ("--device", "--sandbox"):
        sys.exit(agent_of(args[0][2:], args[2]))
    if args and args[0] == "--inside":
        work, run, folder = args[1], args[2], args[3]
        only = args[5].split(",") if len(args) > 5 and args[4] == "--only" else []
        sys.exit(inside(work, folder, run, only))
    if not args:
        sys.exit(__doc__)
    args[0] = os.path.abspath(args[0])
    sys.exit(sealed(args))
