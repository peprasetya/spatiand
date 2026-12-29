#!/usr/bin/env python3
"""Whether this tree's programs still understand those of before, and are understood by them, in what
is computed by the TLS and crypto library: a device not yet updated reaches a host that is, and the other
way round, and what one has sealed the other opens.

    tools/old-and-new.py build          both trees' ends, and a stand-in for a phone's adbd
    tools/old-and-new.py run [case]...  the cases (stream, identity, vault, spatikey, adb), or those named

"Before" is OLD, the last commit on aws-lc (2026-12-29); OLD=<commit> names another. Its tree is written
out of git and built beside this one, with this tree's examples put in it -- tls-ends (spatiand-stream), adb-ends
(spatiand-adb), spatikey-ends (spatikey-core): what each does is in its head, and they use only what
both trees have. The two builds are kept in the scratch folder (WORK, else tools/scratch_dir.py's), where a
second `build` finds the old one done. Rigs start `run` with no network but loopback; it needs none, and
nothing in it leaves this machine's loopback. No real vault, identity or phone is met: all is made up in a
folder of the run's own.
"""
import glob
import os
import re
import shutil
import subprocess
import sys
import tempfile
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from scratch_dir import scratch

OLD = os.environ.get("OLD", "16711136e7fa4a67")
HERE = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
WORK = os.environ.get("WORK") or scratch("old-and-new")
TREE, BIN = os.path.join(WORK, "old-tree"), os.path.join(WORK, "bin")
ENDS = {"tls-ends": "spatiand-stream", "adb-ends": "spatiand-adb", "spatikey-ends": "spatikey-core"}
CODE = "482915"
failed = []


def boringssl():
    """This tree's shared BoringSSL, looked for as third_party/boringssl/rust/bssl-sys/build.rs does."""
    places = [os.environ.get("SPATIAND_BORINGSSL_OUT")]
    places += [os.path.join(p, "../../boringssl") for p in os.environ.get("FFMPEG_PKG_CONFIG_PATH", "").split(":") if p]
    places += [os.path.join(HERE, "third_party/ffmpeg/out/linux/boringssl"), os.path.join(HERE, "third_party/boringssl/out/linux")]
    for place in filter(None, places):
        if os.path.isfile(os.path.join(place, ".version")):
            return os.path.realpath(place)
    sys.exit("no shared BoringSSL built (third_party/boringssl/build.sh linux)")


def build():
    os.makedirs(BIN, exist_ok=True)
    commit = subprocess.run(["git", "-C", HERE, "rev-parse", "--verify", OLD + "^{commit}"], check=True, stdout=subprocess.PIPE, text=True).stdout.strip()
    done = os.path.join(TREE, ".of")
    if not os.path.isfile(done) or open(done).read() != commit:
        shutil.rmtree(TREE, ignore_errors=True)
        os.makedirs(TREE)
        what = ["Cargo.toml", "Cargo.lock", "rust-toolchain.toml", "crates", "third_party/smithay", "third_party/rsmpeg", "third_party/ffmpeg", "third_party/ufbx", "third_party/xkbcommon"]
        archive = subprocess.Popen(["git", "-C", HERE, "archive", commit, "--", *what], stdout=subprocess.PIPE)
        subprocess.run(["tar", "-x", "-C", TREE], check=True, stdin=archive.stdout)
        assert archive.wait() == 0, "git archive"
        open(done, "w").write(commit)
    for end, crate in ENDS.items():
        os.makedirs(os.path.join(TREE, "crates", crate, "examples"), exist_ok=True)
        source = os.path.join("crates", crate, "examples", end + ".rs")
        shutil.copyfile(os.path.join(HERE, source), os.path.join(TREE, source))
    asked = [a for end, crate in ENDS.items() for a in ("-p", crate, "--example", end)]
    for which, tree in (("old", TREE), ("new", HERE)):
        env = dict(os.environ)
        if which == "old":
            env["CARGO_TARGET_DIR"] = os.path.join(WORK, "old-target")
        made = subprocess.run(["cargo", "build", "--release", "--locked", *asked, "--message-format=json-render-diagnostics"], cwd=tree, env=env, stdout=subprocess.PIPE, text=True)
        if made.returncode:
            sys.exit(f"the {which} tree did not build")
        for end in ENDS:
            path = re.findall(r'"executable":"([^"]*/' + end + ')"', made.stdout)[-1]
            shutil.copyfile(path, f"{BIN}/{end}-{which}")
            os.chmod(f"{BIN}/{end}-{which}", 0o755)
    ours = boringssl()
    subprocess.run(["cc", "-O1", "-w", "-DBORINGSSL_PREFIX=spatiand", f"-I{ours}/include", "-o", f"{BIN}/adbd", os.path.join(HERE, "tools/stand-in-adbd.c"),
                    f"-L{ours}/lib", "-lspatiand_boringssl"], check=True)
    print(f"built: before is {commit[:8]}, in {WORK}")


def check(what, good, said=""):
    print(("ok    " if good else "FAIL  ") + what, flush=True)
    if not good:
        failed.append(what)
        print("      " + str(said).strip().replace("\n", "\n      ")[-3000:], flush=True)
    return good


def program(name):
    return os.path.join(BIN, name)


def ended(*args, wait=120):
    """A program run to its end: whether it ended well, and what it said."""
    try:
        done = subprocess.run([str(a) for a in args], stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, timeout=wait)
        return done.returncode == 0, done.stdout
    except subprocess.TimeoutExpired as late:
        return False, f"still running after {wait} s\n{late.stdout}"


class Running:
    """A program that serves: started, waited for until it says so, ended with the case."""

    def __init__(self, says, *args):
        self.log = tempfile.TemporaryFile("w+")
        self.process = subprocess.Popen([str(a) for a in args], stdout=self.log, stderr=subprocess.STDOUT)
        until = time.time() + 20
        while says not in self.said() and self.process.poll() is None and time.time() < until:
            time.sleep(0.05)

    def said(self):
        # The file's own offset is the program's: read by another.
        return os.pread(self.log.fileno(), 1 << 20, 0).decode(errors="replace")

    def finished(self, wait=20):
        try:
            return self.process.wait(wait) == 0
        except subprocess.TimeoutExpired:
            return False

    def end(self):
        if self.process.poll() is None:
            self.process.kill()
        self.process.wait()


def free_port():
    import socket
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


PAIRS = [("old", "old"), ("new", "new"), ("old", "new"), ("new", "old")]


def linked(work, server, client, what, mib="64", datagrams="20000"):
    port = free_port()
    names = {}
    for side, which in (("server", server), ("client", client)):
        good, said = ended(program(f"tls-ends-{which}"), "name", f"{work}/{side}")
        if not check(f"{what}: the {side} has its identity", good and len(said.strip()) == 64, said):
            return
        names[side] = said.strip()
    listening = Running("server listens", program(f"tls-ends-{server}"), "server", f"{work}/server", f"127.0.0.1:{port}", names["client"])
    try:
        good, said = ended(program(f"tls-ends-{client}"), "client", f"{work}/client", f"127.0.0.1:{port}", names["server"], mib, datagrams)
        arrived = re.search(r"(\d+) of (\d+) datagrams", said)
        # Loopback drops some when both ends are busy; nearly all come.
        good = good and "all as it should be" in said and arrived and int(arrived[1]) > int(arrived[2]) * 0.8
        check(f"{what}: messages, {mib} MiB each way over a change of keys, {arrived and arrived[1]} of {datagrams} datagrams, and again", good, said)
        check(f"{what}: the server ends well", listening.finished(), listening.said())
    finally:
        listening.end()


def stream(work):
    for server, client in PAIRS:
        linked(f"{work}/{server}-{client}", server, client, f"stream, server {server}, client {client}")


def identity(work):
    """The certificates and keys that one tree made, loaded and shown by the other."""
    for maker, user in (("old", "new"), ("new", "old")):
        folder = f"{work}/{maker}"
        for side in ("server", "client"):
            ended(program(f"tls-ends-{maker}"), "name", f"{folder}/{side}")
        linked(folder, user, user, f"identity, made by {maker}, used by {user}", "1", "100")


def signature_holds(folder):
    """The passkey's, by the system's OpenSSL."""
    ended("openssl", "pkey", "-pubin", "-inform", "DER", "-in", f"{folder}/passkey.der", "-out", f"{folder}/passkey.pem")
    return ended("openssl", "dgst", "-sha256", "-verify", f"{folder}/passkey.pem", "-signature", f"{folder}/signature", f"{folder}/signed")


def vault(work):
    for maker, other in PAIRS:
        folder = f"{work}/{maker}-{other}"
        os.makedirs(folder)
        steps = [(maker, "make", "is made by"), (other, "read", "is read by"), (other, "again", "is written to by"), (maker, "read", "and read again by"), (maker, "again", "and written to by"), (other, "read", "and read by")]
        for which, step, words in steps:
            good, said = ended(program(f"spatikey-ends-{which}"), step, folder)
            if not check(f"vault: {words} {which}" + (f" (made by {maker})" if step != "make" else ""), good, said):
                break
            if step == "read":
                good, said = signature_holds(folder)
                check(f"vault: OpenSSL takes the passkey's signature by {which}", good, said)


def spatikey(work):
    for holder, device in PAIRS:
        folder = f"{work}/{holder}-{device}"
        os.makedirs(folder)
        serving = Running("serving ", program(f"spatikey-ends-{holder}"), "serve", folder)
        try:
            at = re.search(r"serving (\S+) (\d+)", serving.said())
            good, said = ended(program(f"spatikey-ends-{device}"), "ask", folder, at[1], at[2]) if at else (False, serving.said())
            shown = re.search(r"paired by (\d+ \d+)", said)
            check(f"spatikey: a device of {device} pairs with a holder of {holder} and is answered", good and shown and f"shows {shown[1]}" in serving.said(), said + serving.said())
        finally:
            serving.end()


def adb(work):
    key = os.path.join(HERE, "crates/spatiand-adb/tests/data/test-adbkey.pem")
    for which, code in (("old", CODE), ("new", CODE), ("new", "111111")):
        pairing, connection = free_port(), free_port()
        phone = Running("adbd listens", program("adbd"), pairing, connection, CODE)
        try:
            good, said = ended(program(f"adb-ends-{which}"), f"127.0.0.1:{pairing}", code, f"127.0.0.1:{connection}", key, wait=30)
            if code == CODE:
                check(f"adb: {which} pairs with the stand-in, connects and runs a command", good and "it said: hello" in said and phone.finished(), said + phone.said())
            else:
                check("adb: another code is refused, and says so", not good and "did not take the code" in said, said + phone.said())
        finally:
            phone.end()


def run(named):
    ours = boringssl()
    os.environ["LD_LIBRARY_PATH"] = ":".join(filter(None, [f"{ours}/lib", os.environ.get("LD_LIBRARY_PATH")]))
    cases = [stream, identity, vault, spatikey, adb]
    if unknown := set(named) - {c.__name__ for c in cases}:
        sys.exit(f"no such case: {', '.join(sorted(unknown))}")
    for end in glob.glob(f"{BIN}/*-new") + glob.glob(f"{BIN}/*-old"):
        # What it is a comparison of: one tree's ends load the shared file, the other's have aws-lc in them.
        loads = "libspatiand_boringssl_" in subprocess.run(["readelf", "-dW", end], stdout=subprocess.PIPE, text=True).stdout
        if os.environ.get("OLD") is None:
            check(f"{os.path.basename(end)} {'loads' if end.endswith('new') else 'does not load'} the shared BoringSSL", loads == end.endswith("new"))
    with tempfile.TemporaryDirectory(prefix="old-and-new-") as work:
        for case in cases:
            if not named or case.__name__ in named:
                folder = os.path.join(work, case.__name__)
                os.mkdir(folder)
                case(folder)
    print(f"{len(failed)} failed" if failed else "all as before")
    sys.exit(1 if failed else 0)


if __name__ == "__main__":
    if sys.argv[1:] == ["build"]:
        build()
    elif sys.argv[1:2] == ["run"]:
        run(sys.argv[2:])
    else:
        sys.exit(__doc__)
