#!/usr/bin/env python3
"""The room's fixes of 2026-12-09 in the snapshot room (SPATIAND_BACKEND=snapshot), with no
display, no glasses and none of the buddy's own:

    bad_text_input  a client with the keyboard sends `zwp_text_input_v3.set_text_change_cause(2)`
                    and a content type the protocol does not define (hint 0x400, purpose 99): the
                    room goes on (it panicked in smithay's text input before patch 0004's fix).
                    The client is this file itself (`--bad-client`): Wayland written out by hand,
                    a window of its own with a picture, so that a click gives it the keyboard
    caps            Caps Lock pressed, then an emoji from the on-screen keyboard, which sends a
                    new keymap; three a's typed after it are AAA in SpatiQuill (smithay patch 0005)
    f13             an emoji from the on-screen keyboard, then F13 pressed as on a real keyboard:
                    F13 types nothing in SpatiQuill, not the emoji again (`typed_text::real_key`)
    caps_freed      the on-screen keyboard's emoji hovered page after page: the raised caps of a
                    page turned away from are let go of (`Scene::prune_key_caps`, read in the log)
    settings_shot   the settings' "Take a screenshot" chosen with the pad while the room's pointer
                    is aimed, and a layout's screenshot command given with the settings open: each
                    picture saved is the room with neither the card nor the pointer in it -- the
                    same as a view of it taken before anything was opened, and not as the views
                    with the card up or with the pointer -- and the shutter is handed to the sound
                    server once for each (`crate::shot`). Where a PipeWire server answers, the
                    shutter is played into a null sink of the test's own and found in a recording
                    of that sink's monitor: two bursts of the shutter's length

    tools/room-fix-e2e.py [target/debug] [out-folder]

RFX_CASES=caps,f13 runs only those. RFX_ROOM=<a spatiand> runs another build of the room (an
older one, to see what it did). The pictures are to be looked at.

Nothing of anyone else's is touched: a home and a runtime folder of the test's own, no headset,
no input devices, no sound; removed after, and whatever the room started ended by its home.
"""

import array
import json
import mmap
import os
import shutil
import signal
import socket
import struct
import subprocess
import sys
import tempfile
import time
import wave

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from scratch_dir import done, scratch  # noqa: E402  (a rig's files go on disk, not in /tmp's memory)
from e2e_png import read_png  # noqa: E402

ENTER = "key:28"


def buffer_fd(name):
    """A file to share pixels through: a memfd on Linux, an unlinked file where there is none (a Mac)."""
    if hasattr(os, "memfd_create"):
        return os.memfd_create(name)
    fd, path = tempfile.mkstemp(prefix=name)
    os.unlink(path)
    return fd


def end_by_home(home):
    """Every process still there whose HOME is `home`, killed: read from /proc, or from `ps -E`
    where there is no /proc (a Mac, where it shows the environment of one's own processes)."""
    want = f"HOME={home}"
    if os.path.isdir("/proc"):
        for pid in filter(str.isdigit, os.listdir("/proc")):
            try:
                if any(v == want.encode() for v in open(f"/proc/{pid}/environ", "rb").read().split(b"\0")):
                    os.kill(int(pid), signal.SIGKILL)
            except OSError:
                pass
        return
    listing = subprocess.run(["ps", "-Eww", "-axo", "pid=,command="], capture_output=True, text=True).stdout
    for line in listing.splitlines():
        pid, _, rest = line.strip().partition(" ")
        if pid.isdigit() and int(pid) != os.getpid() and f" {want} " in f" {rest} ":
            try:
                os.kill(int(pid), signal.SIGKILL)
            except OSError:
                pass


# ---------------------------------------------------------------------------------------------
# The misbehaving client.

def bad_client():
    """A Wayland client that maps a window titled `badti` and, once its text input is told it has
    the keyboard, sends what the protocol does not define. Says what it did on stderr."""
    path = os.path.join(os.environ["XDG_RUNTIME_DIR"], os.environ.get("WAYLAND_DISPLAY", "wayland-0"))
    sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    sock.connect(path)
    say = lambda *a: print("bad-client:", *a, file=sys.stderr, flush=True)

    def send(obj, opcode, body=b"", fds=()):
        msg = struct.pack("<II", obj, ((8 + len(body)) << 16) | opcode) + body
        if fds:
            sock.sendmsg([msg], [(socket.SOL_SOCKET, socket.SCM_RIGHTS, struct.pack(f"{len(fds)}i", *fds))])
        else:
            sock.sendall(msg)

    def u(*values):
        return b"".join(struct.pack("<I", v & 0xFFFFFFFF) for v in values)

    def string(text):
        data = text.encode() + b"\0"
        return u(len(data)) + data + b"\0" * (-len(data) % 4)

    buffer = b""

    def events():
        nonlocal buffer
        while True:
            while len(buffer) >= 8:
                obj, word = struct.unpack("<II", buffer[:8])
                size, opcode = word >> 16, word & 0xFFFF
                if len(buffer) < size:
                    break
                body, buffer = buffer[8:size], buffer[size:]
                yield obj, opcode, body
            data = sock.recv(65536)
            if not data:
                say("the room closed the connection")
                return
            buffer += data

    send(1, 1, u(2))  # wl_display.get_registry -> 2
    send(1, 0, u(3))  # wl_display.sync -> 3
    globals_ = {}
    stream = events()
    for obj, opcode, body in stream:
        if obj == 2 and opcode == 0:
            name, length = struct.unpack("<II", body[:8])
            interface = body[8:8 + length - 1].decode()
            version = struct.unpack("<I", body[8 + ((length + 3) & ~3):][:4])[0]
            globals_[interface] = (name, version)
        elif obj == 3:
            break
    wanted = [("wl_compositor", 4, 4), ("wl_shm", 1, 5), ("xdg_wm_base", 1, 6), ("wl_seat", 1, 7), ("zwp_text_input_manager_v3", 1, 8)]
    for interface, version, new in wanted:
        if interface not in globals_:
            say(f"no {interface} in the room")
            return
        name, _ = globals_[interface]
        send(2, 0, u(name) + string(interface) + u(version, new))  # wl_registry.bind
    send(4, 0, u(9))  # wl_compositor.create_surface -> 9
    send(6, 2, u(10, 9))  # xdg_wm_base.get_xdg_surface -> 10
    send(10, 1, u(11))  # xdg_surface.get_toplevel -> 11
    send(11, 2, string("badti"))  # xdg_toplevel.set_title
    send(8, 1, u(12, 7))  # zwp_text_input_manager_v3.get_text_input -> 12
    send(9, 6)  # wl_surface.commit
    w, h = 400, 300
    attached = False
    sent = False
    for obj, opcode, body in stream:
        if obj == 1 and opcode == 0:
            say("protocol error from the room:", body[:64])
        elif obj == 6 and opcode == 0:
            send(6, 3, body[:4])  # xdg_wm_base.pong
        elif obj == 10 and opcode == 0:
            send(10, 4, body[:4])  # xdg_surface.ack_configure
            if not attached:
                fd = buffer_fd("badti")
                os.ftruncate(fd, w * h * 4)
                with mmap.mmap(fd, w * h * 4) as pixels:
                    pixels.write(b"\x40\x80\xc0\xff" * (w * h))
                send(5, 0, u(13) + u(w * h * 4), fds=[fd])  # wl_shm.create_pool -> 13
                os.close(fd)
                send(13, 0, u(14, 0, w, h, w * 4, 1))  # wl_shm_pool.create_buffer -> 14 (xrgb8888)
                send(9, 1, u(14, 0, 0))  # wl_surface.attach
                send(9, 2, u(0, 0, w, h))  # wl_surface.damage
                attached = True
            send(9, 6)
            say("window committed")
        elif obj == 12 and opcode == 0 and not sent:
            say("the text input has the keyboard: sending a change cause of 2 and content type 0x400/99")
            send(12, 1)  # enable
            send(12, 4, u(2))  # set_text_change_cause(2): the protocol has 0 and 1
            send(12, 5, u(0x400, 99))  # set_content_type: no hint 0x400, no purpose 99
            send(12, 7)  # commit
            send(1, 0, u(15))  # sync -> 15: answered only if the room is still there
            sent = True
        elif obj == 15:
            say("the room answered after the bad requests")


# ---------------------------------------------------------------------------------------------

def main():
    target = os.path.abspath(sys.argv[1] if len(sys.argv) > 1 else "target/debug")
    out = os.path.abspath(sys.argv[2] if len(sys.argv) > 2 else "target/room-fix-e2e")
    os.makedirs(out, exist_ok=True)
    room_bin = os.path.abspath(os.environ.get("RFX_ROOM") or os.path.join(target, "spatiand"))
    quill = os.path.join(target, "spatiquill")
    work = tempfile.mkdtemp(prefix="room-fix-e2e-", dir=scratch("room-fix-e2e"))
    only = [c for c in os.environ.get("RFX_CASES", "").split(",") if c]
    failures = []
    logs = {}

    def want(name):
        return not only or name in only

    def check(what, ok):
        print(("ok    " if ok else "FAIL  ") + what, flush=True)
        if not ok:
            failures.append(what)

    def run(name, steps, client, rust_log="info", more_env=None):
        home = os.path.join(work, name, "home")
        os.makedirs(home)
        runtime = tempfile.mkdtemp(prefix="rfx-", dir="/tmp")
        os.chmod(runtime, 0o700)
        launcher = os.path.join(work, name, "client.sh")
        client_log = os.path.join(out, f"{name}-client.log")
        open(launcher, "w").write(f'#!/bin/sh\nexec {client} 2>>"{client_log}"\n')
        os.chmod(launcher, 0o755)
        open(client_log, "w").close()
        env = dict(os.environ)
        for drop in ("DISPLAY", "WAYLAND_DISPLAY", "PROMPT_COMMAND", "ENV", "BASH_ENV", "SPATIQUILL_FOLDER", "SPATIAND_ASSIST_KEY"):
            env.pop(drop, None)
        env.update({
            "XDG_RUNTIME_DIR": runtime,
            "HOME": home,
            "XDG_CONFIG_HOME": os.path.join(home, ".config"),
            "XDG_CACHE_HOME": os.path.join(home, ".cache"),
            "XDG_DATA_HOME": os.path.join(home, ".local", "share"),
            "SPATIAND_APPS_CONFIG": os.path.join(home, "cfg"),
            "SHELL": "/bin/bash",
            "LANG": "C.UTF-8",
            "PS1": "$ ",
            "EGL_PLATFORM": "surfaceless",
            "SPATIAND_BACKEND": "snapshot",
            "SPATIAND_SNAPSHOT": os.path.join(out, f"{name}.png"),
            "SPATIAND_SNAPSHOT_MODE": "flat",
            "SPATIAND_CLIENT": launcher,
            "SPATIAND_CLIENT_WAIT": "30",
            "SPATIAND_HMD": "null",
            "SPATIAND_INPUT": "off",
            "SPATIAND_MEDIA_MUTE": "1",
            "SPATIAND_STEPS": ";".join(steps),
            "RUST_LOG": rust_log,
        })
        env.update(more_env or {})
        log = os.path.join(out, f"{name}-spatiand.log")
        with open(log, "w") as f:
            room = subprocess.Popen([room_bin], env=env, stdout=f, stderr=subprocess.STDOUT)
            try:
                status = room.wait(timeout=300)
            except subprocess.TimeoutExpired:
                room.kill()
                status = room.wait()
        # Whatever the room started and is still there, ended by its home.
        time.sleep(1.5)
        end_by_home(home)
        shutil.rmtree(runtime, ignore_errors=True)
        logs[name] = (open(log, errors="replace").read(), open(client_log, errors="replace").read(), status)
        return logs[name]

    def described(name):
        said = []
        for line in logs[name][0].splitlines():
            if "describe: said " in line:
                try:
                    said.append(json.loads(line.split("describe: said ", 1)[1]))
                except ValueError:
                    said.append({"text": line})
        return said

    def last_lines(name, prefix):
        said = described(name) + [{}]
        return [l.strip() for l in said[0].get("text", "").splitlines() if l.strip().startswith(prefix)]

    quill_start = ["wait:4", "window:SpatiQuill", "click:0.5,0.5", "wait:1"]
    emoji = ["command:keyboard", "wait:2", "roomkey:\U0001F600", "roomclick", "wait:1", "roomkey:\U0001F602", "roomclick", "wait:1", "command:keyboard", "wait:1"]

    if want("bad_text_input"):
        room, client, status = run("bad_text_input", ["wait:4", "window:badti", "click:0.5,0.5", "wait:2",
                                                      f"dump:{os.path.join(out, 'bad_text_input-after.png')}", "wait:1"],
                                   f'"{sys.executable}" "{os.path.abspath(__file__)}" --bad-client')
        check(f"bad_text_input: the client was given the keyboard and sent them ({[l for l in client.splitlines() if 'sending' in l][:1]})", "sending" in client)
        panicked = [l for l in room.splitlines() if "panicked" in l]
        check(f"bad_text_input: the room did not panic ({panicked[:1]})", not panicked)
        check(f"bad_text_input: the room answered after them ({[l for l in client.splitlines() if 'answered' in l][:1]})", "answered after" in client)
        check(f"bad_text_input: the room ran its steps to the end (exit {status})", status == 0 and os.path.exists(os.path.join(out, "bad_text_input-after.png")))

    if want("caps"):
        run("caps", quill_start + ["type:echo caps-", "key:58"] + emoji + ["window:SpatiQuill", "key:30", "key:30", "key:30", "key:58", ENTER, "wait:2",
                                   "describe", f"dump:{os.path.join(out, 'caps-quill.png')}"], f'"{quill}"')
        lines = last_lines("caps", "caps-")
        check(f"caps: Caps Lock kept across the emoji's keymap ({lines})", "caps-\U0001F602AAA" in lines)

    if want("f13"):
        run("f13", quill_start + ["type:echo f13-"] + emoji + ["window:SpatiQuill", "key:183", "type:-end", ENTER, "wait:2",
                                  "describe", f"dump:{os.path.join(out, 'f13-quill.png')}"], f'"{quill}"')
        lines = last_lines("f13", "f13-")
        check(f"f13: F13 typed nothing after the emoji, not the emoji again ({lines})", "f13-\U0001F602-end" in lines)

    if want("caps_freed"):
        steps = quill_start + ["command:keyboard", "wait:2", "head:0,28", "roomkey:\U0001F600", "roomclick", "wait:1"]
        # Three faces of the first page hovered, each drawn raised (a view draws what is hovered);
        # then the page turned, and drawn.
        for n, face in enumerate(("\U0001F600", "\U0001F602", "\U0001F60D")):
            steps += [f"roomkey:{face}", "wait:0.3", f"view:{os.path.join(out, f'caps_freed-hover{n}.png')}"]
        for turn in range(3):
            steps += ["roomkey:→", "roomclick", "wait:0.5", f"view:{os.path.join(out, f'caps_freed-page{turn}.png')}"]
        run("caps_freed", steps, f'"{quill}"', rust_log="info,spatiand::scene=debug")
        freed = [l.split("let go of ", 1)[1] for l in logs["caps_freed"][0].splitlines() if "raised key caps" in l]
        check(f"caps_freed: caps of pages turned away from let go of ({freed[:4]})", any(not f.startswith("0 ") for f in freed))

    if want("settings_shot"):
        settings_shot(run, check, out, work)

    done(work)
    print(f"\n{len(failures)} failed" if failures else "\nall passed")
    sys.exit(1 if failures else 0)


def differing(a, b, by=12, but=None):
    """How many pixels of two pictures of one size differ by more than `by` in a channel; those in
    the box `but` (left, top, right, bottom) are not counted."""
    (wa, ha, ra), (wb, hb, rb) = a, b
    if (wa, ha) != (wb, hb):
        return wa * ha
    left, top, right, bottom = but or (0, 0, 0, 0)
    return sum(
        1
        for y in range(ha)
        for x, (p, q) in enumerate(zip(ra[y], rb[y]))
        if (abs(p[0] - q[0]) > by or abs(p[1] - q[1]) > by or abs(p[2] - q[2]) > by) and not (left <= x < right and top <= y < bottom)
    )


def bursts(path, floor=0.02):
    """The stretches of a WAV louder than `floor` of full scale, as (start, length) in seconds,
    two that lie within a fifth of a second of each other counted as one."""
    with wave.open(path) as w:
        rate, channels = w.getframerate(), w.getnchannels()
        samples = array.array("h", w.readframes(w.getnframes()))
    loud = [i // channels / rate for i, s in enumerate(samples) if abs(s) > floor * 32768]
    found = []
    for t in loud:
        if found and t - (found[-1][0] + found[-1][1]) < 0.2:
            found[-1][1] = t - found[-1][0]
        else:
            found.append([t, 0.0])
    return [(round(a, 3), round(b, 3)) for a, b in found]


def settings_shot(run, check, out, work):
    shots = os.path.join(out, "settings_shot-pictures")
    shutil.rmtree(shots, ignore_errors=True)
    view = lambda name: os.path.join(out, f"settings_shot-{name}.png")
    # A window that never changes (this file's own client), so that two pictures of the room
    # differ only by what the room draws over it.
    steps = ["wait:3", "window:badti", f"view:{view('before')}",
             # The pointer aimed off the card, so that a ray is drawn and no row is pointed at.
             "control:steam", "wait:1", "roomaim:0.93,0.9", "hudrow:Take a screenshot", "wait:0.5", f"view:{view('card')}",
             "control:a", "wait:1.5", f"view:{view('pointer')}",
             # And by a layout's command, the settings open again.
             "control:steam", "wait:1", "command:screenshot", "wait:1.5"]
    # The shutter into a null sink of the test's own on the sound server this user has, and that
    # sink's monitor recorded. `state.restore-props`: the session manager would otherwise give
    # the stream the volume it remembers for pw-cat on this machine (deepmagpie: muted).
    sound = None
    server = os.environ.get("XDG_RUNTIME_DIR", f"/run/user/{os.getuid()}")
    heard = os.path.join(work, "settings_shot-heard.wav")
    more_env = {"SPATIAND_SCREENSHOTS": shots}
    if shutil.which("pw-cli") and subprocess.run(["pw-cli", "info", "0"], capture_output=True, timeout=10).returncode == 0:
        sink = f"spatiand-test-shutter-{os.getpid()}"
        node = "{ factory.name=support.null-audio-sink node.name=%s media.class=Audio/Sink object.linger=false audio.position=[FL FR] }" % sink
        sound = [subprocess.Popen(["pw-cli", "-m", "create-node", "adapter", node], stdin=subprocess.PIPE, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)]
        time.sleep(1)
        sound.append(subprocess.Popen(["pw-record", "--target", sink, "-P", "{ stream.capture.sink=true }", "--rate", "48000", "--channels", "2", heard],
                                      stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL))
        time.sleep(1)
        more_env.update({"PIPEWIRE_RUNTIME_DIR": server, "PIPEWIRE_NODE": sink, "PIPEWIRE_PROPS": "{ state.restore-props=false }"})
    try:
        room, _, status = run("settings_shot", steps, f'"{sys.executable}" "{os.path.abspath(__file__)}" --bad-client', more_env=more_env)
        time.sleep(1)
    finally:
        for p in reversed(sound or []):
            p.send_signal(signal.SIGINT)
            try:
                p.wait(timeout=5)
            except subprocess.TimeoutExpired:
                p.kill()
    check(f"settings_shot: the room ran its steps to the end (exit {status})", status == 0)
    saved = [l.split("screenshot saved to ", 1)[1].split(" (", 1)[0] for l in room.splitlines() if "screenshot saved to " in l]
    check(f"settings_shot: a picture for the row and one for the command ({[os.path.basename(p) for p in saved]})", len(saved) == 2 and all(os.path.exists(p) for p in saved))
    cursor = [l.split("hudrow: ", 1)[1] for l in room.splitlines() if "hudrow: " in l]
    check(f"settings_shot: the row was chosen with the pad ({cursor})", any("Take a screenshot" in c and "cursor is on" in c for c in cursor))
    if len(saved) == 2 and all(os.path.exists(p) for p in saved):
        before, card, pointer = (read_png(view(n)) for n in ("before", "card", "pointer"))
        controls = (differing(before, card), differing(before, pointer))
        check(f"settings_shot: the views with the card and with the pointer do differ from the room alone ({controls[0]} and {controls[1]} pixels)", controls[0] > 20000 and controls[1] > 100)
        for what, path in zip(("the row's", "the command's"), saved):
            shutil.copy(path, view("row" if what == "the row's" else "command"))
            shot = read_png(path)
            # The status pill's clock may have gone on a minute since the view, and the pill is as
            # wide as its text: 58 pixels seen for one digit, 798 when 18:41 became 18:42 and the
            # pill grew with it (2026-12-29, over the 400 once allowed). So the pill's corner is
            # left out and the rest is the same picture. The pointer alone is some 2000 pixels,
            # all the way down the picture; the card over 800 000.
            pill = (shot[0] - 220, 0, shot[0], 90)
            rest = differing(before, shot, but=pill)
            check(
                f"settings_shot: {what} picture is the room with no card and no pointer ({rest} pixels from the view before but for the clock's corner, {differing(before, shot)} with it, {shot[0]}x{shot[1]})",
                rest <= 20,
            )
    handed = [l for l in room.splitlines() if "shutter: " in l]
    check(f"settings_shot: the shutter was handed to the sound server for each picture ({[l.split('shutter: ', 1)[1] for l in handed]})",
          len([l for l in handed if "samples handed to" in l]) == 2)
    if sound:
        found = bursts(heard) if os.path.exists(heard) else []
        check(f"settings_shot: two shutters heard in the null sink's monitor, each about an eighth of a second ({found})",
              len(found) == 2 and all(0.06 <= length <= 0.2 for _, length in found))
    else:
        print("      settings_shot: no PipeWire server answers here; the shutter was not listened for", flush=True)


if __name__ == "__main__":
    if sys.argv[1:2] == ["--bad-client"]:
        bad_client()
    else:
        main()
