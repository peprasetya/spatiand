#!/usr/bin/env python3
"""Dictation learns from a word put right by hand, end to end in the snapshot room
(SPATIAND_BACKEND=snapshot), with no display, no glasses, no microphone and none of the buddy's
own.

The window is the SDK's notepad (`crates/spatiand-app/examples/notepad.rs`), a Spatiand client
titled "Zorbiand notes": it takes what is typed, answers `describe` with its text, and stands in
for the buddy's hand -- a file `old=>new` (NOTEPAD_EDIT) is applied to its text before it next
answers `describe`. The microphone is a WAV file (SPATIAND_LISTEN_WAV, by the room's `dictate:`
step); what it says does not matter, because hemera is a stand-in of the rig's own on a port of
its own, answering each `/v1/audio/transcriptions` with the next scripted phrase and its words'
probabilities (`verbose_json`). Every request it is sent is written to the out-folder
(requests.jsonl), and it never hands anything on to a real hemera.

    A  dictated: "I restarted Passion on the deck and it works." (" Passion" at 0.40):
       typed as heard, nothing learnt yet
    -  the hand: "Passion" made "Zorbiand" in the window
    B  dictated again in the same window ("Then nothing else happened today."): the room reads
       the window, sees the word put right and learns it -- its log says
       `glossary: learnt a name of 8 letters from a correction by hand`, and the glossary file has
       `zorbiand`, heard as `passion`, source `corrected`
    C  "Passion is up again." (" Passion" at 0.40): typed "Zorbiand is up again." -- the name
       is in the window's title and text, so it fits
    D  (control) "My passion is music." (all at 0.97): typed as heard

    python3 tools/glossary-e2e.py [speech.wav] [target/debug] [out-folder]

The WAV defaults to the first of /home/paulus/data/tmp/glossary/rig/speech/. Build first:
`cargo build -p spatiand` and `cargo build -p spatiand-app --example notepad`. PASS/FAIL a line
per expectation; non-zero exit on any failure. Logs, the stand-in's requests, the notepad's text
and the glossary file are kept in the out-folder (default target/glossary-e2e).

Nothing of anyone else's is touched: a home, a settings folder (SPATIAND_APPS_CONFIG) and a runtime
folder of the rig's own, no headset (SPATIAND_HMD=null), no input devices (SPATIAND_INPUT=off);
the home on disk (tools/scratch_dir.py), removed after with the runtime folder.
"""

import glob
import http.server
import json
import os
import re
import shutil
import signal
import subprocess
import sys
import tempfile
import threading
import time
import wave

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from scratch_dir import done, scratch  # noqa: E402

SPEECH = "/home/paulus/data/tmp/glossary/rig/speech"
NAME = "Zorbiand"
TITLE = f"{NAME} notes"


def words(text, low=None, p=0.9, low_p=0.40):
    """Whisper's words of `text`, each with a space before it, `low` at `low_p`."""
    out = []
    for w in text.split(" "):
        bare = re.sub(r"\W", "", w)
        out.append({"word": " " + w, "probability": low_p if low and bare == low else p})
    return out


# The phrases, in the order the room asks for them.
PHRASES = [
    ("A", "I restarted Passion on the deck and it works.", words("I restarted Passion on the deck and it works.", "Passion", 0.9)),
    ("B", "Then nothing else happened today.", words("Then nothing else happened today.", p=0.95)),
    ("C", "Passion is up again.", words("Passion is up again.", "Passion", 0.95)),
    ("D", "My passion is music.", words("My passion is music.", p=0.97)),
]


class Hemera:
    """A stand-in hemera: transcriptions answered from PHRASES in order; a chat (the small model
    asked about an unsure word) answered "none"; model lists empty. Every request logged."""

    def __init__(self, log_path):
        self.log_path = log_path
        self.next = 0
        self.lock = threading.Lock()
        owner = self

        class Handler(http.server.BaseHTTPRequestHandler):
            protocol_version = "HTTP/1.0"

            def log_message(self, *a):
                pass

            def reply(self, code, body, kind="application/json"):
                data = body if isinstance(body, bytes) else json.dumps(body).encode()
                self.send_response(code)
                self.send_header("Content-Type", kind)
                self.send_header("Content-Length", str(len(data)))
                self.end_headers()
                self.wfile.write(data)

            def do_GET(self):
                owner.note("GET", self.path, {})
                if self.path.startswith("/hemera/api/status"):
                    self.reply(200, {"instances": [], "loading": []})
                elif self.path.startswith("/v1/models"):
                    self.reply(200, {"data": []})
                else:
                    self.reply(404, {"error": "not here"})

            def do_POST(self):
                body = self.rfile.read(int(self.headers.get("Content-Length") or 0))
                if self.path.startswith("/v1/audio/transcriptions"):
                    fields = dict(re.findall(rb'name="(\w+)"\r\n\r\n([^\r]*)\r\n', body))
                    with owner.lock:
                        n = owner.next
                        owner.next += 1
                    label, text, ws = PHRASES[n] if n < len(PHRASES) else ("-", "", [])
                    owner.note("POST", self.path, {"n": n, "phrase": label, "answer": text,
                                                    "prompt": fields.get(b"prompt", b"").decode(errors="replace"),
                                                    "language": fields.get(b"language", b"").decode(errors="replace"),
                                                    "audio_bytes": len(body)})
                    self.reply(200, {"text": " " + text, "language": "en", "segments": [{"text": " " + text, "words": ws}]})
                elif self.path.startswith("/v1/chat/completions"):
                    try:
                        request = json.loads(body or b"{}")
                    except ValueError:
                        request = {}
                    owner.note("POST", self.path, {"messages": request.get("messages"), "stream": request.get("stream")})
                    if request.get("stream"):
                        self.send_response(200)
                        self.send_header("Content-Type", "text/event-stream")
                        self.end_headers()
                        for chunk in ({"choices": [{"index": 0, "delta": {"content": "none"}, "finish_reason": None}]},
                                      {"choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}]}):
                            self.wfile.write(b"data: " + json.dumps(chunk).encode() + b"\n\n")
                        self.wfile.write(b"data: [DONE]\n\n")
                    else:
                        self.reply(200, {"choices": [{"message": {"role": "assistant", "content": "none"}, "finish_reason": "stop"}]})
                else:
                    owner.note("POST", self.path, {})
                    self.reply(404, {"error": "not here"})

        class Server(http.server.ThreadingHTTPServer):
            def handle_error(self, request, address):
                if not isinstance(sys.exc_info()[1], (BrokenPipeError, ConnectionResetError)):
                    super().handle_error(request, address)

        self.server = Server(("127.0.0.1", 0), Handler)
        self.server.daemon_threads = True
        self.port = self.server.server_address[1]
        threading.Thread(target=self.server.serve_forever, daemon=True).start()

    def note(self, method, path, what):
        with self.lock, open(self.log_path, "a") as f:
            f.write(json.dumps({"at": time.time(), "method": method, "path": path, **what}, ensure_ascii=False) + "\n")

    def stop(self):
        self.server.shutdown()


def sixteen_bit(path, work):
    """`path` if it is a 16-bit PCM WAV (what the room reads), else a 16-bit copy of it."""
    with wave.open(path) as w:
        channels, width, rate, frames = w.getnchannels(), w.getsampwidth(), w.getframerate(), w.readframes(w.getnframes())
    if width == 2:
        return path
    samples = []
    for i in range(0, len(frames), width):
        b = frames[i:i + width]
        if width == 1:
            v = (b[0] - 128) << 8
        else:
            v = int.from_bytes(b, "little", signed=True) >> (8 * (width - 2))
        samples.append(v.to_bytes(2, "little", signed=True))
    out = os.path.join(work, "speech16.wav")
    with wave.open(out, "wb") as w:
        w.setnchannels(channels)
        w.setsampwidth(2)
        w.setframerate(rate)
        w.writeframes(b"".join(samples))
    return out


def texts_of(path):
    """Every text the notepad has had, in order."""
    out = []
    try:
        for line in open(path):
            try:
                out.append(json.loads(line)["text"])
            except (ValueError, KeyError):
                pass
    except OSError:
        pass
    return out


def main():
    args = sys.argv[1:]
    wav = args[0] if args and args[0].endswith(".wav") else None
    if wav:
        args = args[1:]
    else:
        found = sorted(glob.glob(os.path.join(SPEECH, "*.wav")))
        if not found:
            sys.exit(f"no speech: give a WAV as the first argument, or put one in {SPEECH}")
        wav = found[0]
    if not os.path.isfile(wav):
        sys.exit(f"no such WAV: {wav}")
    target = os.path.abspath(args[0] if len(args) > 0 else "target/debug")
    out = os.path.abspath(args[1] if len(args) > 1 else "target/glossary-e2e")
    room_bin = os.path.join(target, "spatiand")
    notepad = os.path.join(target, "examples", "notepad")
    for need, how in ((room_bin, "cargo build -p spatiand"), (notepad, "cargo build -p spatiand-app --example notepad")):
        if not os.path.isfile(need):
            sys.exit(f"{need} is not there: {how}")
    os.makedirs(out, exist_ok=True)
    for old in ("requests.jsonl", "notepad-text.jsonl", "spatiand.log", "glossary.json"):
        if os.path.exists(os.path.join(out, old)):
            os.remove(os.path.join(out, old))

    work = tempfile.mkdtemp(prefix="glossary-e2e-", dir=scratch("glossary-e2e"))
    wav = sixteen_bit(os.path.abspath(wav), work)
    home = os.path.join(work, "home")
    config = os.path.join(home, "cfg")
    shared = os.path.join(config, "apps")
    os.makedirs(shared, exist_ok=True)
    runtime = tempfile.mkdtemp(prefix="gle2e-", dir="/tmp")
    os.chmod(runtime, 0o700)
    edit = os.path.join(work, "edit")
    text_log = os.path.join(out, "notepad-text.jsonl")
    requests = os.path.join(out, "requests.jsonl")
    open(requests, "w").close()

    hemera = Hemera(requests)
    json.dump({"hemera": f"http://127.0.0.1:{hemera.port}", "dictation": {"languages": ["en"], "words": []}},
              open(os.path.join(shared, "ai.json"), "w"))

    steps = ["wait:4", f"window:{NAME}",
             f"dictate:{wav}", "wait:2",   # A
             f"dictate:{wav}", "wait:4",   # B: the hand's edit is in by now (below)
             f"dictate:{wav}", "wait:2",   # C
             f"dictate:{wav}", "wait:2",   # D
             "describe"]

    env = dict(os.environ)
    for drop in ("DISPLAY", "WAYLAND_DISPLAY", "PROMPT_COMMAND", "ENV", "BASH_ENV", "SPATIAND_ASSIST_KEY", "SPATIAND_LISTEN_WAV", "SPATIAND_WINDOW"):
        env.pop(drop, None)
    env.update({
        "XDG_RUNTIME_DIR": runtime,
        "HOME": home,
        "XDG_CONFIG_HOME": os.path.join(home, ".config"),
        "XDG_CACHE_HOME": os.path.join(home, ".cache"),
        "XDG_DATA_HOME": os.path.join(home, ".local", "share"),
        "SPATIAND_APPS_CONFIG": config,
        "LANG": "C.UTF-8",
        "EGL_PLATFORM": "surfaceless",
        "SPATIAND_BACKEND": "snapshot",
        "SPATIAND_SNAPSHOT": os.path.join(out, "room.png"),
        "SPATIAND_SNAPSHOT_MODE": "flat",
        "SPATIAND_CLIENT": notepad,
        "SPATIAND_CLIENT_WAIT": "30",
        "SPATIAND_HMD": "null",
        "SPATIAND_INPUT": "off",
        "SPATIAND_MEDIA_MUTE": "1",
        "SPATIAND_STEPS": ";".join(steps),
        "NOTEPAD_TITLE": TITLE,
        "NOTEPAD_TEXT": text_log,
        "NOTEPAD_EDIT": edit,
        "RUST_LOG": "info,spatiand_voice=debug",
    })

    # The hand: once A's phrase is in the window, "Passion" made "Zorbiand" there -- applied by
    # the notepad before it next answers `describe`, which is B's start.
    hand = {}

    def the_hand():
        until = time.time() + 120
        while time.time() < until:
            if any("I restarted Passion on the deck" in t for t in texts_of(text_log)):
                open(edit, "w").write(f"Passion=>{NAME}\n")
                hand["at"] = time.time()
                return
            time.sleep(0.2)

    threading.Thread(target=the_hand, daemon=True).start()
    log = os.path.join(out, "spatiand.log")
    with open(log, "w") as f:
        room = subprocess.Popen([room_bin], env=env, stdout=f, stderr=subprocess.STDOUT)
        try:
            room.wait(timeout=400)
        except subprocess.TimeoutExpired:
            room.kill()
            room.wait()
    hemera.stop()
    # Anything the room started and left: ended by its home, which is the rig's alone.
    time.sleep(1.0)
    for pid in filter(str.isdigit, os.listdir("/proc")):
        try:
            if any(v == f"HOME={home}".encode() for v in open(f"/proc/{pid}/environ", "rb").read().split(b"\0")):
                os.kill(int(pid), signal.SIGKILL)
        except OSError:
            pass

    room_log = open(log, errors="replace").read()
    texts = texts_of(text_log)
    final = texts[-1] if texts else ""
    glossary_files = glob.glob(os.path.join(shared, "glossary", "*.json"))
    book = {}
    for path in glossary_files:
        try:
            book = json.load(open(path))
        except (OSError, ValueError):
            pass
    shutil.copy(glossary_files[0], os.path.join(out, "glossary.json")) if glossary_files else None
    asked = [json.loads(l) for l in open(requests)]
    heard = [r for r in asked if r["path"].startswith("/v1/audio/transcriptions")]

    failures = []

    def check(what, ok, detail=""):
        print(("PASS  " if ok else "FAIL  ") + what + (f"  [{detail}]" if detail and not ok else ""), flush=True)
        if not ok:
            failures.append(what)

    check(f"the room exited by itself (code {room.returncode})", room.returncode == 0)
    check(f"hemera was asked four transcriptions ({len(heard)})", len(heard) == 4, [r.get("phrase") for r in heard])
    a_text = texts[0] if texts else ""
    a_typed = [t for t in texts if "I restarted" in t]
    check("A: typed as heard, \"I restarted Passion on the deck and it works.\"",
          bool(a_typed) and "I restarted Passion on the deck and it works." in a_typed[0], a_typed[:1] or a_text)
    check("the hand's edit was applied before B's look", "at" in hand and not os.path.exists(edit) and "I restarted Zorbiand on the deck and it works." in final,
          f"hand={hand}, edit left={os.path.exists(edit)}")
    learnt = [l for l in room_log.splitlines() if "glossary: learnt a name of 8 letters from a correction by hand" in l]
    check("B: the room's log says glossary: learnt a name of 8 letters from a correction by hand", len(learnt) == 1, f"{len(learnt)} such lines")
    term = (book.get("terms") or {}).get("zorbiand") or {}
    check("B: the glossary has zorbiand, heard as passion, source corrected",
          "passion" in (term.get("heard_as") or {}) and "corrected" in (term.get("sources") or []), json.dumps(term)[:300])
    check("B: typed as heard", "Then nothing else happened today." in final, final)
    check("C: typed \"Zorbiand is up again.\"", "Zorbiand is up again." in final and "Passion is up again." not in final, final)
    check("D: typed unchanged, \"My passion is music.\"", "My passion is music." in final, final)
    print(f"      the notepad's text at the end: {final!r}")
    print(f"logs, requests, the notepad's text and the glossary in {out}")

    shutil.rmtree(runtime, ignore_errors=True)
    done(work)
    sys.exit(1 if failures else 0)


if __name__ == "__main__":
    main()
