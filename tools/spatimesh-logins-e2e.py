#!/usr/bin/env python3
"""A profile's sealed logins and a machine with no key for them, end to end: SpatiMesh (Chromium,
patch 0080) in the room's snapshot backend, two made-up machines over one made-up shared folder,
and a made-up SpatiKey that gives the key, keeps the asker waiting (a vault not yet opened), says
no, or is not there at all.

What happened on 2026-12-18: the Deck's first start of a SpatiMesh with sealed logins, SpatiKey
still shut. The profile opened at once on the Deck's logins of days before; Google turned them
away; and once the key came, that logout was written over the folder's logins as the Deck's news.

    wait     B has logins of before and no key; SpatiKey waits for the wearer. No window of the
             profile is shown and nothing here or in the folder changes; the key given, the window
             shows with the folder's logins
    no       the same, and the wearer says no: no window, nothing changed, SpatiMesh ends
    away     the same with no SpatiKey to ask: the window shows on what B had; a login lost here
             meanwhile (as a site turning a stale one away) is not written to the folder; the key
             there at a later start, the folder's logins are taken as they are, and A still has its own

    marked   a file put back in the folder by hand while its last holder was shut, the site named
             in that machine's cookies-awaited.json: taken as it is, nothing written over it

    tools/spatimesh-logins-e2e.py [out-folder]

SPL_MESH=<SpatiMesh's run.sh>, SPL_ROOM=<spatiand>, SPL_CASES=wait,no,away,marked. Nothing of anyone's
is touched: homes, settings, runtime folder, vault and logins are the test's own and made up.
"""

import base64
import hashlib
import json
import os
import shutil
import socket
import struct
import subprocess
import sys
import tempfile
import threading
import time
import urllib.request

here = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, here)
from scratch_dir import done, scratch  # noqa: E402

MESH = os.environ.get("SPL_MESH", "/media/shared/Linux/App/spatimesh-chromium/package/spatiand-chromium/run.sh")
ROOM = os.environ.get("SPL_ROOM", os.path.join(os.path.dirname(here), "target/debug/spatiand"))
FFMPEG = os.path.join(os.path.dirname(here), "third_party/ffmpeg/out/linux/lib")
KEY = base64.b64encode(hashlib.sha256(b"a made-up key for the test").digest()).decode()
SITES = ("alpha.example.com", "beta.example.com")

failed = []


def check(what, ok):
    print(("ok    " if ok else "FAIL  ") + what, flush=True)
    if not ok:
        failed.append(what)


class Vault:
    """SpatiKey's socket, made up: `mode` is key, wait (until it is changed), no; asked counts."""

    def __init__(self, path):
        self.path, self.mode, self.asked = path, "key", 0
        self.server = socket.socket(socket.AF_UNIX)
        self.server.bind(path)
        self.server.listen(8)
        threading.Thread(target=self.serve, daemon=True).start()

    def serve(self):
        while True:
            try:
                conn, _ = self.server.accept()
            except OSError:
                return
            threading.Thread(target=self.answer, args=(conn,), daemon=True).start()

    def answer(self, conn):
        try:
            n = struct.unpack(">I", conn.recv(4, socket.MSG_WAITALL))[0]
            request = json.loads(conn.recv(n, socket.MSG_WAITALL))
            if request.get("op") != "logins_key":
                reply = {"id": request.get("id"), "err": {"code": "failed", "message": "not asked of this vault"}}
            else:
                self.asked += 1
                while self.mode == "wait":
                    time.sleep(0.2)
                if self.mode == "key":
                    reply = {"id": request.get("id"), "ok": {"key": KEY}}
                else:
                    reply = {"id": request.get("id"), "err": {"code": "denied", "message": "the wearer said no"}}
            data = json.dumps(reply).encode()
            conn.sendall(struct.pack(">I", len(data)) + data)
        except Exception:
            pass
        finally:
            conn.close()

    def close(self):
        self.server.close()
        try:
            os.unlink(self.path)
        except OSError:
            pass


class Browser:
    """DevTools' browser target, by Python alone."""

    def __init__(self, port):
        self.port, self.n, self.buf = port, 0, b""
        for _ in range(90):
            try:
                version = json.load(urllib.request.urlopen(f"http://127.0.0.1:{port}/json/version", timeout=2))
                break
            except Exception:
                time.sleep(0.5)
        else:
            raise RuntimeError("SpatiMesh's DevTools did not answer")
        path = version["webSocketDebuggerUrl"].split(f":{port}", 1)[1]
        self.sock = socket.create_connection(("127.0.0.1", port))
        key = base64.b64encode(os.urandom(16)).decode()
        self.sock.sendall(f"GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n"
                          f"Sec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\n\r\n".encode())
        while b"\r\n\r\n" not in self.buf:
            self.buf += self.sock.recv(4096)
        self.buf = self.buf.split(b"\r\n\r\n", 1)[1]

    def exact(self, n):
        while len(self.buf) < n:
            chunk = self.sock.recv(1 << 20)
            if not chunk:
                raise EOFError
            self.buf += chunk
        out, self.buf = self.buf[:n], self.buf[n:]
        return out

    def call(self, method, params=None):
        self.n += 1
        data = json.dumps({"id": self.n, "method": method, "params": params or {}}).encode()
        header = bytearray([0x81])
        if len(data) < 126:
            header.append(0x80 | len(data))
        elif len(data) < 65536:
            header.append(0x80 | 126)
            header += struct.pack(">H", len(data))
        else:
            header.append(0x80 | 127)
            header += struct.pack(">Q", len(data))
        mask = os.urandom(4)
        self.sock.sendall(bytes(header) + mask + bytes(b ^ mask[i % 4] for i, b in enumerate(data)))
        self.sock.settimeout(30)
        whole = b""
        while True:
            b1, b2 = self.exact(2)
            n = b2 & 0x7F
            if n == 126:
                n = struct.unpack(">H", self.exact(2))[0]
            elif n == 127:
                n = struct.unpack(">Q", self.exact(8))[0]
            payload = self.exact(n)
            if (b1 & 0x0F) not in (0, 1):
                continue
            whole += payload
            if b1 & 0x80:
                message, whole = json.loads(whole), b""
                if message.get("id") == self.n:
                    return message

    def logins(self):
        """The made-up sites' cookies here, as "site:name=value" in order."""
        cookies = self.call("Storage.getCookies").get("result", {}).get("cookies", [])
        return " ".join(sorted(f"{c['domain'].lstrip('.')}:{c['name']}={c['value']}" for c in cookies if c["domain"].lstrip(".") in SITES))

    def login(self, site, name, value):
        self.call("Storage.setCookies", {"cookies": [{
            "name": name, "value": value, "domain": site, "path": "/", "secure": True, "httpOnly": True,
            "expires": time.time() + 86400 * 30, "url": f"https://{site}/"}]})

    def logout(self, site, name):
        # As a page of the site's does it: there is no browser-wide "delete one cookie".
        target = self.call("Target.createTarget", {"url": "about:blank"})["result"]["targetId"]
        session = self.call("Target.attachToTarget", {"targetId": target, "flatten": False})["result"]["sessionId"]
        inner = json.dumps({"id": 1, "method": "Network.deleteCookies", "params": {"name": name, "domain": site, "path": "/"}})
        self.call("Target.sendMessageToTarget", {"sessionId": session, "message": inner})
        time.sleep(1)
        self.call("Target.closeTarget", {"targetId": target})


def main():
    out = os.path.abspath(sys.argv[1] if len(sys.argv) > 1 else "target/spatimesh-logins-e2e")
    os.makedirs(out, exist_ok=True)
    cases = [c for c in os.environ.get("SPL_CASES", "wait,no,away,marked").split(",") if c]
    for case in cases:
        one(case, out)
    print("FAILED: " + "; ".join(failed) if failed else "all passed")
    sys.exit(1 if failed else 0)


def one(case, out):
    work = tempfile.mkdtemp(prefix=f"{case}-", dir=scratch("spatimesh-logins-e2e"))
    runtime = tempfile.mkdtemp(prefix="spl-", dir="/tmp")
    shared = os.path.join(work, "shared")
    os.makedirs(os.path.join(shared, "spatimesh"))
    sealed = os.path.join(shared, "spatimesh", "profiles", "default", "cookies-sealed")
    vault = None
    port = [19400 + os.getpid() % 300]

    def files():
        """The sealed folder as it is: each site's file by the hash of what is in it."""
        if not os.path.isdir(sealed):
            return {}
        return {name: hashlib.sha256(open(os.path.join(sealed, name), "rb").read()).hexdigest()[:12] for name in sorted(os.listdir(sealed)) if name.endswith(".json")}

    def machine(name):
        config = os.path.join(work, name, "config")
        if not os.path.isdir(config):
            os.makedirs(os.path.join(config, "apps"))
            os.symlink(os.path.join(shared, "spatimesh"), os.path.join(config, "apps", "spatimesh"))
        return config

    def run(name, label, seconds, during, key_socket=True):
        """SpatiMesh as machine `name` in a room, for `seconds` at most; `during(browser, log)`
        while it is up. Returns how many windows the room was given."""
        config, home = machine(name), os.path.join(work, name, "home")
        os.makedirs(home, exist_ok=True)
        port[0] += 1
        mesh_log = os.path.join(out, f"{case}-{label}-spatimesh.log")
        launcher = os.path.join(work, f"{label}.sh")
        open(launcher, "w").write(
            f'#!/bin/sh\nexec env LD_LIBRARY_PATH="{FFMPEG}" "{MESH}" --no-sandbox --enable-logging=stderr '
            f'--remote-debugging-port={port[0]} --user-data-dir="{work}/{name}/mesh" about:blank 2>"{mesh_log}"\n')
        os.chmod(launcher, 0o755)
        env = dict(os.environ)
        for drop in ("DISPLAY", "WAYLAND_DISPLAY", "SPATIKEY_SOCKET"):
            env.pop(drop, None)
        env.update({
            "XDG_RUNTIME_DIR": runtime, "HOME": home, "XDG_CONFIG_HOME": os.path.join(home, ".config"),
            "XDG_CACHE_HOME": os.path.join(home, ".cache"), "XDG_DATA_HOME": os.path.join(home, ".local", "share"),
            "SPATIAND_APPS_CONFIG": config, "EGL_PLATFORM": "surfaceless", "SPATIAND_BACKEND": "snapshot",
            "SPATIAND_SNAPSHOT": os.path.join(out, f"{case}-{label}-room.png"), "SPATIAND_SNAPSHOT_MODE": "flat",
            "SPATIAND_CLIENT": launcher, "SPATIAND_CLIENT_WAIT": "60", "SPATIAND_HMD": "null", "SPATIAND_INPUT": "off",
            "SPATIAND_MEDIA_MUTE": "1", "SPATIAND_STEPS": f"wait:{seconds}", "RUST_LOG": "info",
            # With no SpatiKey to ask: a socket that is not there.
            "SPATIKEY_SOCKET": vault.path if key_socket else os.path.join(runtime, "no-vault.sock"),
        })
        room_log = os.path.join(out, f"{case}-{label}-spatiand.log")

        def windows():
            return open(room_log, errors="replace").read().count("new toplevel")

        with open(room_log, "w") as f:
            room = subprocess.Popen([ROOM], env=env, stdout=f, stderr=subprocess.STDOUT)
        try:
            browser = None
            try:
                browser = Browser(port[0])
            except Exception as error:
                print(f"      ({label}: {error})")
            during(browser, windows, lambda: open(mesh_log, errors="replace").read())
            # Closed as a wearer closes it, so that the profile is left closed, not held: a
            # browser killed is one the next machine has to ask after.
            if browser:
                try:
                    browser.call("Browser.close")
                except Exception:
                    pass
                for _ in range(30):
                    if not subprocess.run(["pgrep", "-f", f"user-data-dir={work}/{name}/mesh"], capture_output=True).stdout:
                        break
                    time.sleep(0.5)
        finally:
            room.terminate()
            try:
                room.wait(timeout=20)
            except subprocess.TimeoutExpired:
                room.kill()
            # The test's own browser alone: the one on this folder.
            for _ in range(20):
                mine = subprocess.run(["pgrep", "-f", f"user-data-dir={work}/{name}/mesh"], capture_output=True, text=True).stdout.split()
                if not mine:
                    break
                subprocess.run(["kill", *mine])
                time.sleep(0.5)
        if os.environ.get("SPL_TELL"):
            print(f"      after {label}: {files()}")
        return windows()

    def until(what, seconds=40):
        end = time.time() + seconds
        while time.time() < end:
            if what():
                return True
            time.sleep(0.5)
        return False

    try:
        vault = Vault(os.path.join(runtime, "vault.sock"))

        # A logs in to both sites; B takes them, with the key; A logs in again to alpha (as a site
        # that changes its login as it goes). B is then a machine with logins of before...
        def a_first(browser, windows, log):
            until(lambda: windows() > 0)
            browser.login(SITES[0], "s1", "old")
            browser.login(SITES[1], "s2", "kept")
            until(lambda: len(files()) == 2)
        run("A", "1-a", 90, a_first)
        check(f"{case}: A's two logins sealed in the folder ({list(files())})", len(files()) == 2)

        def b_first(browser, windows, log):
            until(lambda: "s1=old" in browser.logins() and "s2=kept" in browser.logins())
            check(f"{case}: B, with the key, has them ({browser.logins()})", "s1=old" in browser.logins() and "s2=kept" in browser.logins())
        run("B", "2-b", 90, b_first)

        def a_again(browser, windows, log):
            until(lambda: "s1=old" in browser.logins())
            before = files()
            browser.login(SITES[0], "s1", "new")
            until(lambda: files().get(SITES[0] + ".json") != before.get(SITES[0] + ".json"))
        run("A", "3-a", 90, a_again)
        # ...and with no key, as one that has never asked SpatiKey.
        os.unlink(os.path.join(machine("B"), "local", "spatimesh-chromium", "logins-key.json"))
        folder = files()

        if case == "wait":
            vault.mode, vault.asked = "wait", 0

            def waits(browser, windows, log):
                until(lambda: vault.asked > 0, 30)
                check(f"{case}: SpatiKey was asked before anything opened", vault.asked > 0)
                time.sleep(15)
                check(f"{case}: no window while SpatiKey waits for the wearer ({windows()})", windows() == 0)
                # (What B had of a profile another machine held since is let go as it starts.)
                check(f"{case}: nothing of the folder's given to B yet ({browser.logins()})", "s1=new" not in browser.logins())
                check(f"{case}: the folder as it was", files() == folder)
                vault.mode = "key"
                check(f"{case}: the key given, the window shows", until(lambda: windows() > 0, 40))
                until(lambda: "s1=new" in browser.logins(), 20)
                check(f"{case}: and B has the folder's logins ({browser.logins()})", browser.logins() == f"{SITES[0]}:s1=new {SITES[1]}:s2=kept")
            run("B", "4-b", 120, waits)

        if case == "no":
            vault.mode, vault.asked = "no", 0

            def refused(browser, windows, log):
                until(lambda: "the profile is not opened" in log(), 40)
                check(f"{case}: the wearer's no: the profile is not opened", "the profile is not opened" in log())
                time.sleep(5)
                check(f"{case}: no window ({windows()})", windows() == 0)
                check(f"{case}: the folder as it was", files() == folder)
            run("B", "4-b", 90, refused)
            vault.mode = "key"

            def after(browser, windows, log):
                check(f"{case}: at the next start, with the key, the window shows", until(lambda: windows() > 0, 40))
                until(lambda: "s1=new" in browser.logins(), 20)
                check(f"{case}: and B has the folder's logins ({browser.logins()})", browser.logins() == f"{SITES[0]}:s1=new {SITES[1]}:s2=kept")
            run("B", "5-b", 90, after)

        if case == "away":
            def without(browser, windows, log):
                check(f"{case}: no SpatiKey to ask: the window shows all the same", until(lambda: windows() > 0, 60))
                check(f"{case}: with none of the folder's logins ({browser.logins()})", "s1=new" not in browser.logins())
                # The site, not signed in to here, gives this browser a cookie of its own.
                browser.login(SITES[0], "s1", "stray")
                until(lambda: "s1=stray" in browser.logins(), 10)
                check(f"{case}: a cookie the site set here meanwhile ({browser.logins()})", "s1=stray" in browser.logins())
                time.sleep(15)
                check(f"{case}: and the folder as it was", files() == folder)
            run("B", "4-b", 120, without, key_socket=False)

            def with_key(browser, windows, log):
                until(lambda: windows() > 0, 40)
                until(lambda: "s1=new" in browser.logins(), 30)
                check(f"{case}: the key there at the next start: the folder's logins taken ({browser.logins()})", browser.logins() == f"{SITES[0]}:s1=new {SITES[1]}:s2=kept")
                time.sleep(8)
            run("B", "5-b", 120, with_key)

            def a_last(browser, windows, log):
                until(lambda: windows() > 0, 40)
                until(lambda: "s1=new" in browser.logins(), 30)
                check(f"{case}: A still has its login ({browser.logins()})", browser.logins() == f"{SITES[0]}:s1=new {SITES[1]}:s2=kept")
            run("A", "6-a", 90, a_last)

        if case == "marked":
            # The folder's file put back by hand while the machine that held the profile last was
            # shut (as the Deck's Google logins were on 2026-12-18), and that machine told to take
            # the folder's for the site (cookies-awaited.json): it does, and writes nothing over it.
            kept = open(os.path.join(sealed, SITES[0] + ".json"), "rb").read()

            def b_changes(browser, windows, log):
                until(lambda: "s1=new" in browser.logins(), 30)
                before = files()
                browser.login(SITES[0], "s1", "gone")
                until(lambda: files().get(SITES[0] + ".json") != before.get(SITES[0] + ".json"))
            run("B", "4-b", 90, b_changes, key_socket=True)
            # (B's key file was taken away above: the vault gives it again.)
            open(os.path.join(sealed, SITES[0] + ".json"), "wb").write(kept)
            json.dump([SITES[0]], open(os.path.join(machine("B"), "local", "spatimesh-chromium", "profiles", "default", "cookies-awaited.json"), "w"))
            folder = files()

            def b_takes(browser, windows, log):
                until(lambda: "s1=new" in browser.logins(), 30)
                check(f"{case}: the machine that held it last takes the file put back ({browser.logins()})", browser.logins() == f"{SITES[0]}:s1=new {SITES[1]}:s2=kept")
                time.sleep(8)
                check(f"{case}: and the folder is as it was put back", files() == folder)
            run("B", "5-b", 90, b_takes)
    finally:
        if vault:
            vault.close()
        shutil.rmtree(runtime, ignore_errors=True)
        shutil.rmtree(work, ignore_errors=True)
        done(scratch("spatimesh-logins-e2e"))


if __name__ == "__main__":
    main()
