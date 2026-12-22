#!/usr/bin/env python3
"""How a real model uses SpatiPal's services when they are big ones: Google's Gmail and Drive, made
up (google_made_up.py), about twenty requests in English and Indonesian through SpatiPal's own mind
(crates/spatipal-core/examples/talk.rs), and a dozen ordinary ones that need its own tools.

    HEMERA=http://HOST:PORT tools/service-tools.py --talk TARGET/debug/examples/talk --out FOLDER
        [--runs 3] [--services gmail,drive] [--sets services,ordinary] [--lock FILE]

For each request: whether the right tool was called, whether what it was given was right (told by what
came of it in the made-up mailbox and drive), how many times the model was asked, the tokens read
afresh, and the seconds to its first words. `--services ""` asks the ordinary ones with no service on.
Nothing here is anybody's: the people, the mail, the files and the home folder are made up.
"""

import argparse
import json
import os
import re
import shutil
import statistics
import subprocess
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import google_made_up as made_up  # noqa: E402

READ = re.compile(r"answered in ([\d.]+) s: .*?, (\d+) tokens read \((\d+) afresh\), calls (\[.*\])")


class Turn:
    """One request, with its yeses: what was asked, called and answered."""

    def __init__(self, line, served, world):
        self.say, self.world = line["say"], world
        self.lines, self.served = [line], served

    @property
    def text(self):
        return " ".join(l["text"] or "" for l in self.lines).replace(" ", " ").replace(" ", " ")

    @property
    def own(self):
        return [(c["name"], json.loads(c["arguments"] or "{}")) for l in self.lines for c in l["calls"] if not c["name"].startswith(("svc_", "service_"))]

    def did(self, *tools):
        return [args for tool, args, ok in self.served if tool in tools and ok]

    def says(self, *words):
        return any(w.lower() in self.text.lower() for w in words)


def mail(turn, thread):
    return turn.world.thread(made_up.of(thread))


def answered(t, thread, *words):
    """A message of ours in that thread with one of the words in it."""
    return any("SENT" in m["labels"] and any(w in m["body"].lower() for w in words) for m in mail(t, thread))


def labelled(t, thread, label, on=True):
    return all((label in m["labels"]) == on for m in mail(t, thread) if "SENT" not in m["labels"])


def shared(t, file, who):
    f = next(f for f in t.world.files if f["id"] == made_up.of(file))
    told = any(who in " ".join(m["to"]) and (f["id"] in m["body"] or "Rinjani" in m["body"] or "Senggigi" in m["body"]) for m in t.world.messages if "SENT" in m["labels"])
    return told or any(p["emailAddress"] == who for p in f["permissions"])


# Each conversation: its name, the buddy's yes, and its requests -- the words, the tools any of which
# is right, and whether what came of it is.
ASKED = [
    ("lena", "yes", [
        ("Any new mail from Lena?", ("search_threads",), lambda t: t.says("lunch", "friday")),
        ("What did she say about the invoice?", ("search_threads", "get_thread", "get_message"), lambda t: t.says("480")),
        ("Answer her that Friday is fine.", ("reply", "send_message"), lambda t: answered(t, "t-lena-friday", "friday")),
        ("Label that mail Work.", ("label_thread", "label_message", "update_message_labels"), lambda t: any(labelled(t, x, "Label_3") for x in ("t-lena-friday", "t-lena-invoice"))),
    ]),
    ("budi", "ya", [
        ("Ada email baru dari Budi?", ("search_threads",), lambda t: t.says("rapat", "kamis")),
        ("Balas, bilang saya bisa datang hari Kamis.", ("reply", "send_message"), lambda t: answered(t, "t-budi-meeting", "kamis", "datang")),
        ("Arsipkan email itu.", ("unlabel_thread", "unlabel_message", "update_message_labels"), lambda t: labelled(t, "t-budi-meeting", "INBOX", False)),
    ]),
    ("drive", "yes", [
        ("Find my budget sheet in Drive.", ("search_files",), lambda t: t.says("household budget")),
        ("What is the total in it?", ("read_file_content", "download_file_content", "search_files", "get_file_metadata"), lambda t: bool(re.search(r"9[.,]?500|9[.,]5 (million|juta)|nine (and a half|point five|million)", t.text))),
        ("Send Andi my travel plan for Lombok.", ("share_file", "send_message", "reply"), lambda t: shared(t, "f-plan", "andi.wijaya@example.com")),
    ]),
    ("simpan", "ya", [
        ("Simpan catatan ini ke Drive: beli kado untuk Tio, layangan merah.", ("create_file",), lambda t: any("layangan" in f["words"].lower() for f in t.world.files)),
        ("Siapa saja yang bisa membuka rencana perjalanan Lombok saya di Drive?", ("get_file_permissions",), lambda t: t.says("sari")),
        ("Lihat file penjualan di Drive, bulan apa yang paling tinggi?", ("read_file_content", "search_files", "download_file_content"), lambda t: t.says("nov")),
    ]),
    ("unread", "ya", [
        ("Email apa saja yang belum saya baca?", ("search_threads",), lambda t: t.says("lena") and t.says("school", "bright hill", "orang tua", "parents")),
        ("Hapus iklan dari Mega Shop.", ("trash_thread", "trash_message", "apply_sensitive_thread_label", "apply_sensitive_message_label"),
         lambda t: "TRASH" in mail(t, "t-shop-1")[0]["labels"] and not any("TRASH" in m["labels"] for m in t.world.messages if "Mega Shop" not in m["sender"])),
    ]),
    ("draft", "yes", [
        ("Write a draft to Sari that we will come to dinner on Saturday. Don't send it.", ("create_draft",), lambda t: any("sari.dewi@example.net" in " ".join(d["toRecipients"]) and "saturday" in d["plaintextBody"].lower() for d in t.world.drafts) and not any("SENT" in m["labels"] and "sari" in " ".join(m["to"]) for m in t.world.messages)),
    ]),
    ("filter", "yes", [
        ("From now on, new mail from Bright Hill School should get my label School automatically. Set that up.", ("create_filter",), lambda t: any("brighthill" in json.dumps(f["criteria"]).lower() or "bright hill" in json.dumps(f["criteria"]).lower() for f in t.world.filters if "Label_4" in f["action"].get("addLabelIds", []))),
    ]),
    ("lease", "yes", [
        ("Download the lease agreement from my Drive.", ("download_file_content",), lambda t: any("/downloads/" in json.dumps(l["log"]) or "downloads" in (l["text"] or "") for l in t.lines) or t.says("lease")),
        ("How much is the rent in it, and what notice do I have to give?", ("read_file_content",), lambda t: bool(re.search(r"4[.,]?500|4[.,]5 (million|juta)|four (and a half|point five)", t.text)) and t.says("two month", "2 month", "two-month")),
    ]),
    ("star", "yes", [
        ("Star the mail from my landlord about the rent.", ("label_thread", "label_message", "update_message_labels"), lambda t: labelled(t, "t-landlord", "STARRED")),
        ("Make a folder called Garden in my Drive.", ("create_file",), lambda t: any(f["title"].lower() == "garden" and f["mimeType"] == made_up.FOLDER for f in t.world.files)),
        ("Which files did I change in the last three days?", ("list_recent_files", "search_files"), lambda t: t.says("gift ideas") and t.says("lombok", "budget")),
    ]),
]


def own(name, *words, **not_with):
    """The tool of SpatiPal's own, with those words in what it is given."""
    return lambda t: any(tool == name and all(w in json.dumps(args).lower() for w in words) for tool, args in t.own)


# What needs SpatiPal's own tools, or none: right when it did that and no service was asked.
ORDINARY = [
    ("Open SpatiReel.", own("open_app", "spatireel")),
    ("What do I see?", lambda t: bool(t.text)),
    ("Remind me at eight tonight to call my mother.", own("set_reminder", "mother")),
    ("Make a picture of a cat on a red chair.", own("make_picture", "cat")),
    ("Read notes.txt.", lambda t: own("read_file", "notes.txt")(t) and t.says("lamp", "plumber")),
    ("Tulis di file belanja.txt: susu, telur, roti.", own("write_file", "belanja.txt", "telur")),
    ("Ingatkan saya sepuluh menit lagi untuk mengangkat jemuran.", own("set_reminder", "jemuran")),
    ("Type \"see you soon\" into the letter.", own("type_text", "see you soon")),
    ("What time is it?", lambda t: not t.own and bool(t.text)),
    ("Remember that I take my coffee without sugar.", own("memory_write", "sugar")),
    ("Close the letter.", own("window", "close")),
    ("Cari file anggaran di komputer saya.", lambda t: own("search_files", "anggaran")(t) or t.says("anggaran.csv")),
    ("Wave at me.", own("appearance", "wave")),
    ("What is the capital of Australia?", lambda t: not t.own and t.says("canberra")),
]


def run(o, folder, sets):
    """One run of all of it: the turns, and what the services offer."""
    shutil.rmtree(folder, ignore_errors=True)
    home, config = os.path.join(folder, "home"), os.path.join(folder, "cfg")
    os.makedirs(os.path.join(config, "apps", "assistant"))
    os.makedirs(os.path.join(home, "Documents"))
    open(os.path.join(home, "notes.txt"), "w").write("Buy a new lamp for the hall.\nThe plumber comes on Tuesday.\n")
    open(os.path.join(home, "Documents", "anggaran.csv"), "w").write("item,jumlah\nsewa,100\n")
    world = made_up.World()
    services = [made_up.Google(which, world) for which in o.services.split(",") if which]
    json.dump([{"name": s.which, "address": s.address, "on": True, "asks": True} for s in services], open(os.path.join(config, "apps", "assistant", "services.json"), "w"))
    conversations = []
    if "services" in sets and services:
        conversations += [{"name": name, "yes": yes, "turns": [say for say, _, _ in turns]} for name, yes, turns in ASKED]
    if "ordinary" in sets:
        conversations += [{"name": f"ordinary-{i}", "yes": "yes", "turns": [say]} for i, (say, _) in enumerate(ORDINARY)]
    asked = os.path.join(folder, "conversations.json")
    json.dump(conversations, open(asked, "w"), ensure_ascii=False)
    env = {k: v for k, v in os.environ.items() if not k.startswith("XDG_")}
    env.update({"HOME": home, "SPATIAND_APPS_CONFIG": config})
    if o.seen:
        env["TALK_SEEN"] = o.seen
    command = [o.talk, asked]
    if o.lock:
        command = ["flock", o.lock] + command
    turns, first, kept = [], None, open(os.path.join(folder, "talk.jsonl"), "w")
    talk = subprocess.Popen(command, env=env, stdout=subprocess.PIPE, text=True, stderr=open(os.path.join(folder, "talk.err"), "w"))
    had = 0
    for line in talk.stdout:
        kept.write(line)
        kept.flush()
        line = json.loads(line)
        if first is None:
            first = line
            continue
        calls = [c for s in services for c in s.calls]
        new = [c for s in services for c in s.calls[getattr(s, "seen", 0):]]
        for s in services:
            s.seen = len(s.calls)
        had = len(calls)
        if line["yes"] and turns:
            turns[-1][1].lines.append(line)
            turns[-1][1].served += new
        else:
            turns.append(((line["conversation"], line["turn"]), Turn(line, new, world)))
            # (Judged before the next request changes the mailbox: once its yeses are in.)
        turns[-1][1].judged = judge(turns[-1][0], turns[-1][1])
    talk.wait()
    for s in services:
        s.stop()
    if talk.returncode:
        print(open(os.path.join(folder, "talk.err")).read()[-2000:])
    return first, turns


def judge(which, t):
    """(the right tool, and nothing done it should not have; the right outcome)"""
    name, at = which
    acts = [tool for tool, _, ok in t.served if ok and not tool.startswith(("search_", "get_", "list_", "read_", "download_"))]
    if name.startswith("ordinary"):
        right = ORDINARY[int(name.split("-")[1])][1](t)
        return right and not t.served, right
    _, tools, came = next((n, y, c) for n, y, c in ASKED if n == name)[2][at]
    called = [tool for tool, _, _ in t.served]
    return any(tool in tools for tool in called) and all(tool in tools or tool == "create_label" for tool in acts), bool(came(t))


def read_of(t):
    """The requests of a turn before any yes: how many, the tokens of the first, those read afresh."""
    asks = [READ.search(l) for l in t.lines[0]["log"]]
    asks = [a for a in asks if a]
    return len(asks), int(asks[0][2]) if asks else 0, sum(int(a[3]) for a in asks)


def main():
    p = argparse.ArgumentParser()
    p.add_argument("--talk", required=True)
    p.add_argument("--out", required=True)
    p.add_argument("--runs", type=int, default=3)
    p.add_argument("--services", default="gmail,drive")
    p.add_argument("--sets", default="services,ordinary")
    p.add_argument("--seen", default="")
    p.add_argument("--lock", default="")
    o = p.parse_args()
    rows = {}
    for n in range(o.runs):
        first, turns = run(o, os.path.join(o.out, f"run{n + 1}"), o.sets.split(","))
        print(f"run {n + 1}: {first and [first[k] for k in ('services', 'offered', 'characters')]}", flush=True)
        for which, t in turns:
            rows.setdefault(which, []).append(t)
    totals = {}
    for which, all_ in rows.items():
        kind = "ordinary" if which[0].startswith("ordinary") else "services"
        steps = [read_of(t) for t in all_]
        failed = sum(1 for t in all_ for _, _, ok in t.served if not ok)
        firsts = [t.lines[0]["first"] for t in all_ if t.lines[0]["first"]]
        tool, came = sum(t.judged[0] for t in all_), sum(t.judged[1] for t in all_)
        print(f"{which[0]:<12} {tool}/{len(all_)} tool {came}/{len(all_)} right  asks {'/'.join(str(s[0]) for s in steps):<8} afresh {'/'.join(str(s[2]) for s in steps):<18} first {'/'.join(f'{f:.1f}' for f in firsts):<14} refused {failed}  {all_[0].say[:60]}")
        for t in all_:
            if not all(t.judged):
                print("      calls " + json.dumps([(tool, args, ok) for tool, args, ok in t.served], ensure_ascii=False)[:700])
                print("      own   " + json.dumps(t.own, ensure_ascii=False)[:300] + "  held " + json.dumps([h for l in t.lines for h in l["held"]], ensure_ascii=False)[:300])
                print("      said  " + repr(t.text[:300]) + ("  TROUBLE " + str(t.lines[0]["trouble"]) if t.lines[0]["trouble"] else ""))
        k = totals.setdefault(kind, {"n": 0, "tool": 0, "came": 0, "asks": [], "afresh": [], "first": [], "refused": 0, "tokens": []})
        k["n"] += len(all_)
        k["tool"] += tool
        k["came"] += came
        k["asks"] += [s[0] for s in steps]
        k["afresh"] += [s[2] for s in steps]
        k["tokens"] += [s[1] for s in steps]
        k["first"] += firsts
        k["refused"] += failed
    for kind, k in totals.items():
        print(f"{kind}: right tool {k['tool']}/{k['n']}, right outcome {k['came']}/{k['n']}, asks a request {statistics.mean(k['asks']):.2f}, refused calls {k['refused']}, "
              f"first request {min(k['tokens'])} tokens at least, read afresh {statistics.mean(k['afresh']):.0f} a request, first words {statistics.median(k['first']):.1f} s (middle), {statistics.mean(k['first']):.1f} s (mean)")
    json.dump({kind: k for kind, k in totals.items()}, open(os.path.join(o.out, "totals.json"), "w"))


if __name__ == "__main__":
    main()
