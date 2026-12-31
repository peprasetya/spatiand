#!/usr/bin/env python3
"""What is open in the spatiand-host that runs here, which restarting it would close.

    tools/host-in-use.py [its control socket]

One line for each window, and one for each application that runs with none: what a closed terminal
left running, an editor's server, something that has only just been started. The host is asked for
both over its control socket (`list` and `running`: crates/spatiand-host/src/control.rs), and
nothing changes by it.

And one line for each of the owner's machines that a file of the shared settings went to or came
from here in the last two minutes (`settings`): it has a SpatiMesh profile open, say, whose session
is saved through this host every half minute, and what is on its way as the host restarts is cut off.

It exits with 0 if nothing is open in it, with 3 if what was printed is, and with anything else if
it did not say, when something may be: it is not there, did not answer to the end, or was built
before 2026-12-23 and does not know `running`, or before 2027 and does not know `settings`.
"""
import os, socket, sys

NOTHING, OPEN, NOT_SAID = 0, 3, 1
NAMED = 4  # of an application's programs, before the rest is a number


def answers(path):
    """The lines of the host's three answers, without their ends, and whether it answered `settings`:
    a host from before that says nothing to it, and answers the two that follow."""
    said, ends, knows = [], 0, False
    with socket.socket(socket.AF_UNIX) as host:
        host.settimeout(5)
        host.connect(path)
        host.sendall(b"settings\nlist\nrunning\n")
        for line in host.makefile("r", encoding="utf-8", errors="replace"):
            if line.startswith("failed"):
                raise OSError(line.strip())
            if line == "settings end\n":
                knows = True
                continue
            if line != "end\n":
                said.append(line.rstrip("\n"))
                continue
            ends += 1
            if ends == 2:
                return said, knows
    raise OSError("it hung up before the end")


def main(argv):
    folder = os.environ.get("XDG_RUNTIME_DIR") or "/tmp/spatiand-host-%d" % os.getuid()
    try:
        said, knows = answers(argv[0] if argv else os.path.join(folder, "spatiand-host", "control"))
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
    crossing = [(line.split(" ", 3)[1:] + ["", ""])[:3] for line in said if line.startswith("settings ")]
    for ago, device, name in crossing:
        print("the settings of %s (%s): a file of them went by %s s ago" % (name, device, ago))
    if windows or running or crossing:
        return OPEN
    if not knows:
        print("the host did not say whose settings go by it: it was built before it could", file=sys.stderr)
        return NOT_SAID
    return NOTHING


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
