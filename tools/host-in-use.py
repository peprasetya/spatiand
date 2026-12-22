#!/usr/bin/env python3
"""What is open in the spatiand-host that runs here, which restarting it would close.

    tools/host-in-use.py [its control socket]

One line for each window, and one for each application that runs with none: what a closed terminal
left running, an editor's server, something that has only just been started. The host is asked for
both over its control socket (`list` and `running`: crates/spatiand-host/src/control.rs), and
nothing changes by it.

It exits with 0 if nothing is open in it, with 3 if what was printed is, and with anything else if
it did not say, when something may be: it is not there, did not answer to the end, or was built
before 2026-12-23 and does not know `running`.
"""
import os, socket, sys

NOTHING, OPEN, NOT_SAID = 0, 3, 1
NAMED = 4  # of an application's programs, before the rest is a number


def answers(path):
    """The lines of the host's two answers, without their ends."""
    said, ends = [], 0
    with socket.socket(socket.AF_UNIX) as host:
        host.settimeout(5)
        host.connect(path)
        host.sendall(b"list\nrunning\n")
        for line in host.makefile("r", encoding="utf-8", errors="replace"):
            if line.startswith("failed"):
                raise OSError(line.strip())
            if line != "end\n":
                said.append(line.rstrip("\n"))
                continue
            ends += 1
            if ends == 2:
                return said
    raise OSError("it hung up before the end")


def main(argv):
    folder = os.environ.get("XDG_RUNTIME_DIR") or "/tmp/spatiand-host-%d" % os.getuid()
    try:
        said = answers(argv[0] if argv else os.path.join(folder, "spatiand-host", "control"))
    except OSError as why:
        print("the host did not say what is open in it: %s" % why, file=sys.stderr)
        return NOT_SAID
    windows = [line.split(" ", 2)[2] for line in said if line.startswith("window ")]
    running = {}
    for line in said:
        if line.startswith("program "):
            pid, app, name = (line.split(" ", 3)[1:] + ["", ""])[:3]
            running.setdefault(app, []).append("%s (pid %s)" % (name, pid))
    for window in windows:
        print(window)
        running.pop(window.split(" ", 1)[0], None)
    for app, programs in sorted(running.items()):
        more = len(programs) - NAMED
        print("%s, with no window: %s%s" % (app, ", ".join(programs[:NAMED]), " and %d more" % more if more > 0 else ""))
    return OPEN if windows or running else NOTHING


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
