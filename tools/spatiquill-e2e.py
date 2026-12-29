#!/usr/bin/env python3
"""SpatiQuill end to end, with no display and no glasses: what a program in the terminal, a paste
and a screen of many glyphs can do to it, and how still it is when nothing happens.

The room's compositor (SPATIAND_BACKEND=snapshot) runs SpatiQuill with bash in a home of the
test's own. Each case is a run of its own, SpatiQuill's picture taken along the way (dump:), and
what it shows asked of it as the room's speech asks (describe):

    typed     a command typed and run, its output on the screen; the folder and the names in it
              as dictation is told them, at home (`~`) and after a `cd`
    title     a program sets a window title of 5000 bytes: SpatiQuill is still there after it
              (it was dropped by the room, and every tab closed), the title cut short
    paste     text with a Control-C in it, put on the clipboard by the terminal's own OSC 52 and
              pasted at bash's prompt: the line after the Control-C is not run
    copies    what a program writes to the clipboard: taken from the tab in use; not from a tab
              behind another, nor from the tab on show of a window that has not the keys, and not
              kept for when it is in use again
    asks      three lines pasted: at bash's prompt nothing is asked and nothing runs; into `sh`,
              which has no paste protection, SpatiQuill asks, and Cancel, Escape and closing run
              nothing, Paste runs them, by the keys and by the pointer; a line with its end is
              asked about, one without is not
    emoji     emoji typed on the room's on-screen keyboard, which have no key: they reach the
              shell whole
    glyphs    the text at its largest and page after page of characters never shown before, more
              than the glyph atlas holds: each page as first drawn is the page drawn again
    held      three tabs, and Control-D pressed in one and kept down for three seconds: its shell
              ends and the other two are there
    idle      how often the window's process and the tab's are woken over ten seconds with
              nothing happening: the window focused with its cursor blinking, and with the
              cursor hidden. Counted by the kernel (voluntary and involuntary switches of every
              thread); printed, and the tab's must be none

    tools/spatiquill-e2e.py [target/debug] [out-folder]

SPQ_CASES=title,paste runs only those. SPQ_BIN=<a spatiquill> runs another build of SpatiQuill
in the same room (an older one, to see what it did). The pictures are to be looked at.

Nothing of anyone else's is touched: a home and a runtime folder of the test's own, no headset,
no input devices; removed after.
"""

import base64
import importlib.util
import json
import os
import shutil
import subprocess
import sys
import tempfile
import threading
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from scratch_dir import done, scratch  # noqa: E402  (a rig's files go on disk, not in /tmp's memory)

sys.dont_write_bytecode = True
here = os.path.dirname(os.path.abspath(__file__))
spec = importlib.util.spec_from_file_location("e2e", os.path.join(here, "e2e_png.py"))
e2e = importlib.util.module_from_spec(spec)
spec.loader.exec_module(e2e)

ENTER = "key:28"
# Control-Shift-V, the paste that is never a literal Control-V; Control-Shift-=, the text bigger.
PASTE = "key:ctrl+shift+47"
TAB, ESCAPE = "key:15", "key:1"
BIGGER = "key:ctrl+shift+13"
# How many pages of the glyphs case, and how many characters two cells wide each has: at the
# largest text a window of 1280 by 820 holds 16 across and 8 down.
PAGES, PAGE = 18, 128


def page(n):
    """Page `n` of the glyphs case: characters no other page has, from the CJK block."""
    first = 0x4E00 + n * PAGE
    return "".join(chr(first + i) for i in range(PAGE))


def osc52(text):
    """A line of a script that puts `text` on the clipboard as a program in a terminal copies
    (`$1` in it is the script's)."""
    ends = text.endswith("\n")
    quoted = '"' + text.rstrip("\n").replace("\\", "\\\\") + '"'
    return f"printf '\\033]52;c;%s\\007' \"$(printf '%s{'\\n' if ends else ''}' {quoted} | base64 | tr -d '\\n')\"\n"


def switches(pid):
    """How often the kernel has let any thread of a process run: woken from a wait, or made to
    give way."""
    total = 0
    try:
        for task in os.listdir(f"/proc/{pid}/task"):
            for line in open(f"/proc/{pid}/task/{task}/status"):
                if "ctxt_switches" in line:
                    total += int(line.split()[-1])
    except OSError:
        return None
    return total


def main():
    target = os.path.abspath(sys.argv[1] if len(sys.argv) > 1 else "target/debug")
    out = os.path.abspath(sys.argv[2] if len(sys.argv) > 2 else "target/spatiquill-e2e")
    os.makedirs(out, exist_ok=True)
    work = tempfile.mkdtemp(prefix="spatiquill-e2e-", dir=scratch("spatiquill-e2e"))
    quill = os.path.abspath(os.environ.get("SPQ_BIN") or os.path.join(target, "spatiquill"))
    logs = {}
    counted = {}
    only = [c for c in os.environ.get("SPQ_CASES", "").split(",") if c]

    def want(name):
        return not only or name in only

    def home_of(name):
        """A home of the case's own: a file and a folder to be named, and the scripts the case
        runs (what is typed in the room's steps cannot hold a `;`)."""
        home = os.path.join(work, name, "home")
        os.makedirs(os.path.join(home, "Projects", "spatiand"))
        for file in ("notes.txt", "Projects/Cargo.toml", "Projects/.hidden"):
            open(os.path.join(home, file), "w").close()
        scripts = {
            "title.sh": "printf '\\033]0;%s\\007' \"$(head -c 5000 /dev/zero | tr '\\0' a)\"\n",
            # OSC 52: onto the clipboard, as a program in a terminal copies.
            "copy.sh": "printf '\\033]52;c;%s\\007' '" + base64.b64encode(f"echo safe\x03\ntouch {home}/pwned\n".encode()).decode() + "'\n",
            # The cursor hidden and nothing typed shown, then a page for each Return, each from the
            # top of a cleared screen, written at once; and it stays (a prompt would be more
            # output, and another drawing).
            "pages.sh": "stty -echo\nprintf '\\033[?25l'\n" + "".join(f"read x\nprintf '\\033[H\\033[2J%s'\n" % page(n) for n in range(PAGES)) + "read x\n",
            # A text put there once a file is there, by a program that has named its tab.
            "later.sh": "printf '\\033]0;later\\007'\nwhile [ ! -e go-$1 ]; do sleep 0.1; done\n" + osc52("text-$1") + "touch .wrote-$1\n",
            "now.sh": osc52("text-$1"),
            # Three lines that each say they were run, one that does with its line end, and
            # without; and what ran so far, put by under a name.
            "three.sh": osc52("echo one >>~/ran\necho two >>~/ran\necho three >>~/ran\n"),
            "line.sh": osc52("echo line >>~/ran\n"),
            "open.sh": osc52("echo open >>~/ran"),
            "so-far.sh": "cat ran 2>/dev/null >so-far-$1\ntouch .so-far-$1\n",
            "hide.sh": "printf '\\033[?25l'\nsleep 600\n",
        }
        for script, text in scripts.items():
            open(os.path.join(home, script), "w").write(text)
        # The shell says it has begun: what is typed before it is (the window's first picture
        # comes before the shell under it) was lost on a busy machine (2026-12-23: the room typed
        # 3 s after the first picture, and that came 6 s late). The steps wait for it
        # (`waitfor:~/...`), not for a time.
        open(os.path.join(home, ".bashrc"), "w").write("touch ~/.shell-began\necho $$ >> ~/.shells\ntrap 'echo $$ >> ~/.ended' EXIT\n")
        return home

    def run(name, steps, during=None, environment=None):
        """One run of the room with SpatiQuill; `during(log, runtime)` runs beside it."""
        home = home_of(name)
        # (A file the room waits for is named from the case's home: `waitfor:~/.shell-began`.)
        steps = [f"waitfor:{home}/{s[len('waitfor:~/'):]}" if s.startswith("waitfor:~/") else s for s in steps]
        runtime = tempfile.mkdtemp(prefix="spq-", dir="/tmp")
        launcher = os.path.join(work, f"{name}.sh")
        open(launcher, "w").write(f'#!/bin/sh\nexec "{quill}"\n')
        os.chmod(launcher, 0o755)
        env = dict(os.environ)
        for drop in ("DISPLAY", "WAYLAND_DISPLAY", "PROMPT_COMMAND", "ENV", "BASH_ENV", "SPATIQUILL_FOLDER"):
            env.pop(drop, None)
        env.update({
            "XDG_RUNTIME_DIR": runtime,
            "HOME": home,
            "XDG_CONFIG_HOME": os.path.join(home, ".config"),
            "XDG_CACHE_HOME": os.path.join(home, ".cache"),
            "XDG_DATA_HOME": os.path.join(home, ".local", "share"),
            "SHELL": "/bin/bash",
            "LANG": "C.UTF-8",
            "PS1": "$ ",
            "EGL_PLATFORM": "surfaceless",
            "SPATIAND_BACKEND": "snapshot",
            "SPATIAND_SNAPSHOT": os.path.join(out, f"{name}.png"),
            "SPATIAND_SNAPSHOT_MODE": "flat",
            "SPATIAND_CLIENT": launcher,
            # (How long its first picture may take at the most: the steps begin when it comes.)
            "SPATIAND_CLIENT_WAIT": "30",
            "SPATIAND_HMD": "null",
            "SPATIAND_INPUT": "off",
            "SPATIAND_STEPS": ";".join(steps),
            "RUST_LOG": "info",
        })
        env.update(environment or {})
        apps = os.path.join(home, ".local", "share", "spatiand-apps.log")
        log = os.path.join(out, f"{name}-spatiand.log")
        with open(log, "w") as f:
            room = subprocess.Popen([os.path.join(target, "spatiand")], env=env, stdout=f, stderr=subprocess.STDOUT)
            if during:
                threading.Thread(target=during, args=(log, runtime), daemon=True).start()
            try:
                room.wait(timeout=300)
            except subprocess.TimeoutExpired:
                room.kill()
                room.wait()
        said = open(apps, errors="replace").read() if os.path.exists(apps) else ""
        if os.path.exists(apps):
            shutil.copy(apps, os.path.join(out, f"{name}-apps.log"))
        logs[name] = (open(log, errors="replace").read(), said, home)
        shutil.rmtree(runtime, ignore_errors=True)

    def described(name):
        """What SpatiQuill answered to each describe step of the run, in order."""
        said = []
        for line in logs.get(name, ("", ""))[0].splitlines():
            if "describe: said " in line:
                try:
                    said.append(json.loads(line.split("describe: said ", 1)[1]))
                except ValueError:
                    said.append({"text": line})
        return said

    # (The room's steps begin once SpatiQuill's window has drawn; the shell in it, a moment or
    # several later.)
    start = ["waitfor:~/.shell-began", "wait:1", "window:SpatiQuill", "click:0.5,0.5", "wait:1"]

    if want("typed"):
        run("typed", start + ["type:echo typed-$((6*7)) && touch .typed", ENTER, "waitfor:~/.typed", "wait:1", "describe", "wait:1", f"dump:{os.path.join(out, 'typed-quill.png')}",
                              "type:cd Projects", ENTER, "wait:2", "describe", "wait:1"])
    if want("title"):
        run("title", start + ["type:sh title.sh", ENTER, "wait:3", "type:echo after-$((1+1))", ENTER, "wait:2", "describe", "wait:1",
                              f"dump:{os.path.join(out, 'title-quill.png')}"])
    if want("paste"):
        run("paste", start + ["type:sh copy.sh", ENTER, "wait:2", "clipboard", "wait:1", PASTE, "wait:3", "describe", "wait:1",
                              f"dump:{os.path.join(out, 'paste-quill.png')}"])
    if want("copies"):
        tell = lambda name: [f"type:touch go-{name}", ENTER, f"waitfor:~/.wrote-{name}", "wait:1", "clipboard", "wait:1"]
        run("copies", start + ["type:sh now.sh first", ENTER, "wait:2", "clipboard", "wait:1",
                               # A tab behind another; and that tab on show again.
                               "type:sh later.sh behind", ENTER, "wait:1", "key:ctrl+shift+20", "wait:2"] + tell("behind") +
                              ["key:ctrl+shift+2", "wait:1", "clipboard", "wait:1",
                               # The tab on show, of a window behind another; and that window again.
                               "type:sh later.sh window", ENTER, "wait:1", "key:ctrl+shift+49", "wait:3", "window:~", "click:0.5,0.5", "wait:1"] + tell("window") +
                              ["window:later", "click:0.5,0.5", "wait:1", "clipboard", "wait:1",
                               "type:sh now.sh last", ENTER, "wait:2", "clipboard", "wait:1"])
    if want("asks"):
        so_far = lambda name: ["wait:1", f"type:sh so-far.sh {name}", ENTER, f"waitfor:~/.so-far-{name}", "wait:0.5"]
        dump = lambda name: ["wait:1", f"dump:{os.path.join(out, f'asks-{name}.png')}"]
        run("asks", start + ["size:1920,1080", "wait:2", "type:sh three.sh", ENTER, "wait:2", PASTE] + dump("bash") + ["key:ctrl+46"] + so_far("bash") +
                            ["type:sh", ENTER, "wait:2", PASTE] + dump("sh") + [ENTER] + so_far("cancel") +
                            [PASTE, "wait:1", ESCAPE] + so_far("escape") +
                            [PASTE, "wait:1", TAB] + dump("lit") + [ENTER] + so_far("paste") + dump("pasted") +
                            [PASTE, "wait:1", "click:0.65,0.41"] + so_far("pointer") +
                            ["type:sh line.sh", ENTER, "wait:2", PASTE] + dump("line") + [ESCAPE] + so_far("line") +
                            ["type:sh open.sh", ENTER, "wait:2", PASTE] + dump("open") + [ENTER] + so_far("open") +
                            # Closing the window that asks: gone, and nothing pasted.
                            ["type:sh three.sh", ENTER, "wait:2", PASTE, "wait:1", "key:ctrl+shift+16", "wait:2"])
    if want("emoji"):
        # The keyboard up, its emoji key (a grinning face), then two of the faces it shows.
        run("emoji", start + ["type:echo faces-", "command:keyboard", "wait:2", "roomkey:\U0001F600", "roomclick", "wait:1",
                              "roomkey:\U0001F602", "roomclick", "wait:1", "roomkey:\U0001F60D", "roomclick", "wait:1",
                              "head:0,28", f"view:{os.path.join(out, 'emoji-room.png')}", "head:0,0", "command:keyboard", "wait:1",
                              "window:SpatiQuill", ENTER, "wait:2", "describe", "wait:1", f"dump:{os.path.join(out, 'emoji-quill.png')}"])
    if want("held"):
        new_tab = ["key:ctrl+shift+20", "wait:2"]
        run("held", start + new_tab + new_tab + ["keydown:29", "keydown:32", "wait:3", "keyup:32", "keyup:29", "wait:1",
                             "type:cp .ended .still", ENTER, "wait:2", "describe", "wait:1"])
    if want("glyphs"):
        # Each page as first drawn, then drawn again for nothing new (the pointer onto the bar
        # and back onto the text changes what it is over) and taken again.
        steps = start + ["pace:0.2"] + [BIGGER] * 12 + ["wait:2", "move:0.5,0.6", "type:sh pages.sh", ENTER, "wait:2"]
        for n in range(PAGES):
            steps += [ENTER, "wait:1.2", f"dump:{os.path.join(out, f'glyphs-{n:02}-first.png')}", "move:0.5,0.04", "wait:0.4", "move:0.5,0.6", "wait:0.6",
                      f"dump:{os.path.join(out, f'glyphs-{n:02}-again.png')}"]
        run("glyphs", steps)

    def count(log, runtime):
        """Ten idle seconds, twice: the window focused and its cursor blinking; then the cursor
        hidden. The room's steps do the waiting; this reads the kernel's counts beside them."""
        time.sleep(9)
        mine = []
        for pid in filter(str.isdigit, os.listdir("/proc")):
            try:
                if f"XDG_RUNTIME_DIR={runtime}".encode() in open(f"/proc/{pid}/environ", "rb").read().split(b"\0"):
                    words = open(f"/proc/{pid}/cmdline", "rb").read().split(b"\0")
                    if os.path.basename(words[0]).startswith(b"spatiquill") or os.path.realpath(f"/proc/{pid}/exe") == os.path.realpath(quill):
                        mine.append((int(pid), "tab" if b"--tab" in words else "window"))
            except OSError:
                pass
        for phase, wait in (("cursor blinking", 10), ("cursor hidden", 10)):
            before = {pid: switches(pid) for pid, _ in mine}
            time.sleep(wait)
            for pid, kind in mine:
                after = switches(pid)
                if after is not None and before[pid] is not None:
                    counted[(phase, kind)] = after - before[pid]
            # Between the two: the steps hide the cursor, and that settles.
            time.sleep(11)

    if want("idle"):
        # 4 + 1 seconds of start, then: idle from 5 to 24 (counted from 9 to 19); the cursor
        # hidden at some 26; idle again (counted from 30 to 40).
        run("idle", start + ["wait:19", "type:sh hide.sh", ENTER, "wait:20", f"dump:{os.path.join(out, 'idle-quill.png')}"], during=count)

    failures = []

    def check(what, ok):
        print(("ok    " if ok else "FAIL  ") + what)
        if not ok:
            failures.append(what)

    def alive(name):
        # Its connection to the room was not closed before the last step, by either side (the
        # room says "its connection closed", or names the protocol error it closed it for).
        room, apps, _ = logs[name]
        last_step = room.rfind("] step: ")
        gone = [at for at in (room.find("its connection closed"), room.find("was disconnected for a protocol error")) if at >= 0]
        return "panicked" not in apps and all(at > last_step for at in gone)

    if "typed" in logs:
        said = described("typed") + [{}, {}]
        check(f"typed: the command's output is on the screen ({[l for l in said[0].get('text', '').splitlines() if 'typed' in l]})", "typed-42" in said[0].get("text", ""))
        check(f"typed: at home the folder is said as ~ ({said[0].get('directory')!r}) with the names in it ({said[0].get('vocabulary')})",
              said[0].get("directory") == "~" and {"notes.txt", "Projects", "title.sh"} <= set(said[0].get("vocabulary", [])))
        check(f"typed: after cd, the folder ({said[1].get('directory')!r}) and its names, not the hidden one ({said[1].get('vocabulary')})",
              said[1].get("directory") == "~/Projects" and said[1].get("vocabulary") == ["Cargo.toml", "spatiand"])
        check(f"typed: the commands typed are told ({said[1].get('commands')})", "cd Projects" in said[1].get("commands", []))
    if "title" in logs:
        said = described("title") + [{}]
        title = said[0].get("title", "")
        check(f"title: SpatiQuill is there after a title of 5000 bytes, and runs what is typed ({[l for l in said[0].get('text', '').splitlines() if 'after-' in l][-1:]})",
              "after-2" in said[0].get("text", "") and alive("title"))
        check(f"title: the title is cut short ({len(title)} characters, {title[:6]!r}...)", title == "a" * 256)
    if "paste" in logs:
        room, _, home = logs["paste"]
        held = [l for l in room.splitlines() if "clipboard: text" in l]
        check(f"paste: the clipboard held the text with its Control-C ({held[-1][-70:] if held else 'nothing'})", any("echo%20safe%03%0Atouch" in l for l in held))
        said = described("paste") + [{}]
        check("paste: the pasted text is on the line", "echo safe" in said[0].get("text", "") and "touch " in said[0].get("text", ""))
        check("paste: the line after the Control-C was not run", not os.path.exists(os.path.join(home, "pwned")))
    if "copies" in logs:
        room, _, _ = logs["copies"]
        held = [next((t for t in ("first", "behind", "window", "last") if f"text-{t}" in l), l[-60:]) for l in room.splitlines() if "clipboard: text" in l]
        check(f"copies: from the tab in use, and from no other, then or later ({held})", held == ["first"] * 5 + ["last"])
    if "asks" in logs:
        _, apps, home = logs["asks"]

        def ran(name):
            path = os.path.join(home, name)
            return open(path).read().split() if os.path.exists(path) else None

        three = ["one", "two", "three"]
        check("asks: at bash's prompt nothing ran", ran("so-far-bash") == [])
        check("asks: in sh, Return on the question as it comes up ran nothing", ran("so-far-cancel") == [])
        check("asks: nor Escape", ran("so-far-escape") == [])
        check(f"asks: Paste, by the keys, ran the three lines ({ran('so-far-paste')})", ran("so-far-paste") == three)
        check(f"asks: and by the pointer ({ran('so-far-pointer')})", ran("so-far-pointer") == three * 2)
        check("asks: a line with its end ran nothing until it was answered", ran("so-far-line") == three * 2)
        check(f"asks: a line without its end is typed, and run by Return ({ran('so-far-open')})", ran("so-far-open") == three * 2 + ["open"])
        check("asks: closing the window that asked ran nothing", ran("ran") == three * 2 + ["open"])
        asked = apps.count("asking before a paste")
        check(f"asks: asked six times, and not by bash nor for the line without its end ({asked})", asked == 6)
        check("asks: SpatiQuill said nothing of what was pasted", "echo" not in apps)
    if "emoji" in logs:
        said = described("emoji") + [{}]
        lines = [l for l in said[0].get("text", "").splitlines() if "\U0001F602" in l or "\U0001F60D" in l]
        check(f"emoji: typed on the room's keyboard, the emoji reach the shell whole ({lines})",
              any(l.strip() == "faces-\U0001F602\U0001F60D" for l in lines) and any("echo faces-\U0001F602\U0001F60D" in l for l in lines))
    if "held" in logs:
        home = logs["held"][2]
        shells = open(os.path.join(home, ".shells")).read().split()
        still = os.path.join(home, ".still")
        ended = open(still).read().split() if os.path.exists(still) else None
        check(f"held: Control-D kept down in one of three shells ({len(shells)}) ended that one alone ({ended or 'none was left to say'})", len(shells) == 3 and ended is not None and len(ended) == 1)
    if "glyphs" in logs:
        filled = logs["glyphs"][1].count("the glyph atlas filled")
        check(f"glyphs: the atlas filled in the middle of a screen ({filled} times in {PAGES} pages)", filled >= 1)
        differ, drawn = [], 0
        for n in range(PAGES):
            first, again = (os.path.join(out, f"glyphs-{n:02}-{which}.png") for which in ("first", "again"))
            if not (os.path.exists(first) and os.path.exists(again)):
                differ.append(f"{n}: not taken")
                continue
            w, h, a = e2e.read_png(first)
            # The text, under the bar: that there is text at all, and where the two differ
            # (the same picture is the same file, which is most of them).
            top = int(h * 0.1)
            drawn += sum(1 for y in range(top, h, 2) for x in range(0, w, 2) if sum(a[y][x]) > 380) > 5000
            if open(first, "rb").read() != open(again, "rb").read():
                b = e2e.read_png(again)[2]
                wrong = sum(1 for y in range(top, h) if a[y] != b[y] for x in range(w) if a[y][x] != b[y][x])
                if wrong:
                    differ.append(f"{n}: {wrong} pixels")
        check(f"glyphs: every page shows its characters ({drawn} of {PAGES})", drawn == PAGES)
        check(f"glyphs: every page as first drawn is the page drawn again ({differ or 'all the same'})", not differ)
    if "idle" in logs:
        for (phase, kind), n in sorted(counted.items()):
            print(f"      idle: {kind} process, {phase}: woken {n} times in ten seconds")
        check("idle: counted, both processes, both ways", len(counted) == 4)
        check(f"idle: the tab's process is not woken at all ({[n for (_, kind), n in counted.items() if kind == 'tab']})",
              all(n == 0 for (_, kind), n in counted.items() if kind == "tab") and len(counted) == 4)
        check("idle: SpatiQuill is still there", alive("idle"))

    # By the home they were given: a tab's process is `spatiquill --tab`, with nothing of the
    # test's in its name.
    time.sleep(1)
    left_over = []
    for pid in filter(str.isdigit, os.listdir("/proc")):
        try:
            if any(v.startswith(f"HOME={work}/".encode()) for v in open(f"/proc/{pid}/environ", "rb").read().split(b"\0")):
                left_over.append(pid)
        except OSError:
            pass
    check(f"nothing of the test is left running ({left_over})", not left_over)
    done(work)
    print(f"pictures and logs in {out}")
    sys.exit(1 if failures else 0)


if __name__ == "__main__":
    main()
