#!/usr/bin/env python3
"""Where a test rig on deepmagpie keeps its temporary files.

/tmp on deepmagpie is memory, which the owner keeps for the models it serves
(2026-12-11), so a rig's scratch homes, profiles, films and logs go on a disk:
the first of these that is there and can be written to --

  1. $SPATIAND_SCRATCH, if set;
  2. the owner's share (sshfs, not always there; his word of 2026-12-11), each
     of DISKS that lies on a mounted file system other than the root's;
  3. /media/shared/Linux/App/.scratch on deepmagpie's own disk;
  4. the system's temporary folder, on any other machine.

Use:  from scratch_dir import scratch; home = scratch("spatipal-e2e")
      done(work)    removes a run's folder, and the job's when no other run is in it
      d=$(python3 tools/scratch_dir.py spatipal-e2e)        (from a shell)

What must stay short or in memory stays where it was: an XDG_RUNTIME_DIR and
its sockets (a socket's path may be 107 bytes at most).

**Nothing a rig starts is handed the session bus of whoever runs it.** A shell
on deepmagpie has DBUS_SESSION_BUS_ADDRESS=unix:path=/run/user/1000/bus, the
owner's own, and a rig that copied its environment for a room, a host or an
application gave them that bus: a test host made itself a monitor of the
notifications on it (2026-12-24, tools/spatipal-e2e.py), and a test Chromium
speaks to it by itself -- its notifications to org.freedesktop.Notifications,
which on deepmagpie is the owner's real host and so his device, media keys,
portals. The variable is dropped from the rig's own process as this module is
read, so that it holds for every program a rig starts, with an environment
made for it or with the rig's own; each rig gives its rooms and hosts a
runtime folder of their own, so no bus is found by default either. A case
that wants a bus starts one and names it in the environment it hands on
(the case `notify` of tools/spatipal-e2e.py). What this does not reach: a
program a rig starts as a unit of the user's manager (`systemd-run --user
--unit`, tools/chromium-test), which gets that manager's environment.
"""
import os
import shutil
import sys
import tempfile

os.environ.pop("DBUS_SESSION_BUS_ADDRESS", None)

DISKS = ["/home/paulus/data/tmp"]
SHARED = "/media/shared/Linux/App/.scratch"


def mounted(place: str) -> bool:
    """Whether `place` is on a file system of its own, not a bare folder left
    behind on the root's disk while the share is away."""
    try:
        return os.stat(place).st_dev != os.stat("/").st_dev and os.stat(place).st_dev != os.stat(os.path.expanduser("~")).st_dev
    except OSError:
        return False


def root() -> str:
    asked = os.environ.get("SPATIAND_SCRATCH")
    places = ([asked] if asked else []) + [d for d in DISKS if mounted(d)] + [SHARED]
    for place in places:
        if os.path.isdir(place) and os.access(place, os.W_OK | os.X_OK):
            return place
    return tempfile.gettempdir()


def scratch(name: str = "") -> str:
    """The folder for one job, made if it is not there."""
    path = os.path.join(root(), name) if name else root()
    os.makedirs(path, exist_ok=True)
    return path


def done(path: str) -> None:
    """Removes one run's folder made in a job's folder, then the job's if it is left empty."""
    shutil.rmtree(path, ignore_errors=True)
    job = os.path.dirname(os.path.abspath(path))
    if job == os.path.abspath(root()):
        return
    try:
        os.rmdir(job)
    except OSError:
        pass


if __name__ == "__main__":
    print(scratch(sys.argv[1] if len(sys.argv) > 1 else ""))
