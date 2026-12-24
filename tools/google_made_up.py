#!/usr/bin/env python3
"""Google's Gmail and Drive as MCP servers, made up: they list the tools Google's real ones list
(crates/spatipal-core/src/data/google-tools.json, read without an account on 2026-12-22) and answer
their calls from a mailbox and a drive of invented people. For SpatiPal's rig (spatipal-e2e.py, the
case `services`) and for measuring how a model uses so many tools (service-tools.py).

As Google's: `initialize`, `tools/list` and each tool's sign-in document
(/.well-known/oauth-protected-resource/<tool>: the scopes any one of which opens it) are answered to
anyone; a call without a token is refused (401) when `token` is set; a parameter a tool does not
have, or one missing, is an error in words.

    tools/google_made_up.py            both, until stopped: prints their addresses
"""

import base64
import hashlib
import http.server
import json
import os
import re
import sys
import threading
import time

LISTS = os.path.join(os.path.dirname(os.path.dirname(os.path.abspath(__file__))), "crates/spatipal-core/src/data/google-tools.json")
ME = "sam@example.org"
DOC, SHEET, FOLDER = ("application/vnd.google-apps." + kind for kind in ("document", "spreadsheet", "folder"))

# A PDF of one page that says it is a lease: small, whole, and base64 when it is downloaded.
PDF = (b"%PDF-1.4\n1 0 obj<</Type/Catalog/Pages 2 0 R>>endobj\n2 0 obj<</Type/Pages/Kids[3 0 R]/Count 1>>endobj\n"
       b"3 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 300 200]/Contents 4 0 R/Resources<</Font<</F 5 0 R>>>>>>endobj\n"
       b"4 0 obj<</Length 58>>stream\nBT /F 14 Tf 20 150 Td (Lease: 4,500,000 a month) Tj ET\nendstream endobj\n"
       b"5 0 obj<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>endobj\ntrailer<</Root 1 0 R>>\n%%EOF\n" + b"% " + b"x" * 900 + b"\n")


def of(name):
    """An id as Google's are, for a thing called `name` here: sixteen digits for a message (a thread's
    is its first message's, as in Gmail), thirty-three letters and digits for a file."""
    told = hashlib.sha256(name.encode())
    if name.startswith("f-"):
        return "1" + base64.urlsafe_b64encode(told.digest())[:32].decode()
    return "19b" + told.hexdigest()[:13]


class World:
    """The mailbox and the drive: made afresh for every run, its dates counted back from now."""

    def __init__(self):
        now = time.time()
        self.messages = []
        self.labels = {"INBOX": "INBOX", "UNREAD": "UNREAD", "STARRED": "STARRED", "SENT": "SENT", "IMPORTANT": "IMPORTANT", "TRASH": "TRASH", "SPAM": "SPAM",
                       "CATEGORY_PROMOTIONS": "CATEGORY_PROMOTIONS", "Label_1": "Family", "Label_2": "Receipts", "Label_3": "Work", "Label_4": "School"}
        lena, budi, andi, sari = "Lena Hartmann <lena@hartmann.example>", "Budi Santoso <budi.santoso@example.com>", "Andi Wijaya <andi.wijaya@example.com>", "Sari Dewi <sari.dewi@example.net>"
        rows = [
            ("t-lena-friday", 25, lena, "Lunch on Friday?", "Hi Sam,\n\nshall we have lunch on Friday at noon, at the place by the river? Tell me if Friday is fine.\n\nLena", "INBOX UNREAD"),
            ("t-lena-invoice", 3 * 1440, lena, "Invoice for the translation", "Hello Sam,\n\nthe invoice for the translation is 480 euros, due on 15 January. Please pay it to the usual account.\n\nLena", "INBOX"),
            ("t-budi-meeting", 40, budi, "Rapat hari Kamis", "Halo Sam,\n\nrapat proyek dipindah ke hari Kamis jam 10 pagi di kantor. Apakah kamu bisa datang?\n\nBudi", "INBOX UNREAD"),
            ("t-budi-report", 6 * 1440, budi, "Laporan bulanan", "Sam, laporan bulanan sudah saya kirim ke tim. Tolong dicek angka penjualannya.\n\nBudi", "INBOX"),
            ("t-andi-file", 2 * 1440, andi, "The travel plan", "Hey Sam, could you send me the travel plan for Lombok when you have it?\n\nAndi", "INBOX"),
            ("t-sari-dinner", 5 * 1440, sari, "Dinner on Saturday", "Dear Sam, will you and the kids come to dinner on Saturday at seven?\n\nSari", "INBOX Label_1"),
            ("t-school", 1440 + 90, "Bright Hill School <office@brighthill.example>", "Parents' evening", "Dear parents, the parents' evening is on 14 January at 18:30 in the hall.", "INBOX UNREAD"),
            ("t-landlord", 4 * 1440, "Harto Rentals <harto@rentals.example>", "Rent for January", "Dear tenant, the rent for January, 4,500,000 rupiah, is due on the 1st.", "INBOX"),
            ("t-shop-1", 300, "Mega Shop <news@megashop.example>", "50% off everything this weekend!", "Our biggest sale of the year. Click here to unsubscribe.", "INBOX UNREAD CATEGORY_PROMOTIONS"),
            ("t-shop-2", 8 * 1440, "Mega Shop <news@megashop.example>", "Last chance: free delivery", "Only today. Click here to unsubscribe.", "INBOX CATEGORY_PROMOTIONS"),
            ("t-bank", 9 * 1440, "North Bank <no-reply@northbank.example>", "Your statement is ready", "Your statement for November is ready in the app.", "INBOX Label_2"),
            ("t-flight", 12 * 1440, "Nusa Air <booking@nusaair.example>", "Your booking NX4K2P", "Jakarta to Lombok, 27 December, 08:15. Two passengers.", "INBOX"),
        ]
        for thread, minutes, who, subject, words, labels in rows:
            self.messages.append({"id": of(thread), "threadId": of(thread), "at": now - minutes * 60, "sender": who, "to": [ME], "subject": subject, "body": words, "labels": labels.split()})
        self.drafts, self.filters = [], []
        self.files = []
        for name, kind, days, words, more in [
            ("f-budget", SHEET, 2, "Budget 2026\nitem,amount\nrent,4500000\nfood,3200000\nschool,1800000\ntotal,9500000", {"title": "Household budget 2026"}),
            ("f-plan", DOC, 1, "Travel plan for Lombok\nDay 1: Senggigi beach. Day 2: Mount Rinjani viewpoint. Day 3: Gili Trawangan by boat.", {"title": "Lombok travel plan"}),
            ("f-lease", "application/pdf", 40, "Lease agreement. The rent is 4,500,000 rupiah a month; notice is two months.", {"title": "Lease agreement.pdf", "bytes": PDF}),
            ("f-notes", DOC, 6, "Meeting notes, project Kite\nBudi: sales numbers by Monday. Andi: new logo.", {"title": "Meeting notes Kite"}),
            ("f-cv", DOC, 90, "Curriculum vitae of Sam Porter", {"title": "CV Sam Porter"}),
            ("f-recipe", DOC, 15, "Rendang: beef, coconut milk, chillies, lemongrass. Four hours on a low fire.", {"title": "Resep rendang"}),
            ("f-photo", "image/png", 20, "", {"title": "garden.png", "bytes": base64.b64decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==")}),
            ("f-taxes", FOLDER, 200, "", {"title": "Taxes"}),
            ("f-letter", DOC, 300, "Letter to the school about the trip", {"title": "Letter to school"}),
            ("f-songs", "text/plain", 33, "Songs to learn: Blackbird, Bengawan Solo", {"title": "songs.txt", "bytes": b"Songs to learn: Blackbird, Bengawan Solo\n" * 6}),
            ("f-sales", SHEET, 3, "Sales by month\nOct,120\nNov,135\nDec,90", {"title": "Penjualan 2026"}),
            ("f-gift", DOC, 0.2, "Gift ideas: a kite for Tio, a book for Maya", {"title": "Gift ideas"}),
        ]:
            self.files.append(dict({"id": of(name), "mimeType": kind, "at": now - days * 86400, "words": words, "owner": ME, "starred": False, "trashed": False, "parentId": "root",
                                    "permissions": [{"id": "p1", "emailAddress": ME, "displayName": "Sam Porter", "role": "owner", "type": "user"}]}, **more))
        next(f for f in self.files if f["id"] == of("f-plan"))["permissions"].append({"id": "p2", "emailAddress": "sari.dewi@example.net", "displayName": "Sari Dewi", "role": "reader", "type": "user"})
        self.made = 0

    def new_id(self, kind):
        self.made += 1
        return of(f"{kind}-new-{self.made}")

    def thread(self, thread):
        return [m for m in self.messages if m["threadId"] == thread]


def when(at):
    return time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime(at))


class Wrong(Exception):
    """A call that will not do: the words go back with isError."""


# --- Gmail's searches ---

def mail_matches(query, m, world):
    """Whether a message is found by a search in Gmail's way (what of it people write: words, from:,
    to:, subject:, is:, in:, label:, category:, has:, newer_than:, after:, OR, -, quotes, brackets)."""
    tokens = re.findall(r'-?[a-z_]+:"[^"]*"|-?[a-z_]+:\([^)]*\)|-?"[^"]*"|[(){}]|[^\s(){}]+', query, re.I)

    def one(token):
        if token.startswith("-") and len(token) > 1:
            return not one(token[1:])
        key, _, value = token.partition(":")
        value = value.strip('"').strip("()")
        everything = (m["sender"] + " " + m["subject"] + " " + m["body"]).lower()
        words = lambda text: all(w.lower() in text.lower() for w in re.split(r"\s+(?:OR\s+)?", value.strip()) if w) if " OR " not in value else any(w.strip().lower() in text.lower() for w in value.split(" OR "))
        names = [world.labels.get(l, l).lower() for l in m["labels"]]
        if not _ or token.startswith('"'):
            return token.strip('"').lower() in everything
        key = key.lower()
        if key == "from":
            return words(m["sender"]) or (value.lower() == "me" and ME in m["sender"])
        if key in ("to", "cc", "bcc", "deliveredto"):
            return any(words(t) for t in m["to"]) or value.lower() == "me"
        if key == "subject":
            return words(m["subject"])
        if key == "is":
            return {"unread": "UNREAD" in m["labels"], "read": "UNREAD" not in m["labels"], "starred": "STARRED" in m["labels"], "important": "IMPORTANT" in m["labels"]}.get(value.lower(), False)
        if key in ("in", "label"):
            return value.lower() in names or value.lower() == "anywhere" or value.lower().replace("-", " ") in names or (value.lower() == "sent" and "SENT" in m["labels"])
        if key == "category":
            return "CATEGORY_" + value.upper() in m["labels"] or (value.lower() == "primary" and not any(l.startswith("CATEGORY_") for l in m["labels"]))
        if key == "has":
            return False
        if key in ("newer_than", "older_than"):
            n = re.match(r"(\d+)([hdwmy])", value)
            ago = int(n[1]) * {"h": 3600, "d": 86400, "w": 7 * 86400, "m": 30 * 86400, "y": 365 * 86400}[n[2]] if n else 0
            return (m["at"] >= time.time() - ago) == (key == "newer_than")
        if key in ("after", "newer", "before", "older"):
            d = re.match(r"(\d{4})[/-](\d{1,2})[/-](\d{1,2})", value)
            at = time.mktime((int(d[1]), int(d[2]), int(d[3]), 0, 0, 0, 0, 0, -1)) if d else float(value or 0)
            return (m["at"] >= at) == (key in ("after", "newer"))
        return token.lower() in everything

    def group(i, close):
        """The terms up to `close`: all of them, but any of those joined by OR or in braces."""
        found, either, any_of = [], False, close == "}"
        while i < len(tokens) and tokens[i] != close:
            if tokens[i] in "({":
                value, i = group(i + 1, ")" if tokens[i] == "(" else "}")
            elif tokens[i] in ("OR", "|"):
                either, i = True, i + 1
                continue
            elif tokens[i] in ("AND", ")", "}"):
                i += 1
                continue
            else:
                value = one(tokens[i])
            if either and found:
                found[-1] = found[-1] or value
            else:
                found.append(value)
            either, i = False, i + 1
        return (any(found) if any_of else all(found)), i

    return group(0, None)[0] and ("TRASH" not in m["labels"] or "trash" in query.lower())


# --- Drive's searches ---

TERMS = {"title", "fullText", "mimeType", "modifiedTime", "viewedByMeTime", "createdTime", "parentId", "ancestors", "owner", "readers", "writers", "creator", "sharedFrom", "sharedTo", "visibility", "sharedWithMe", "starred", "trashed"}


def drive_matches(query, f):
    """Whether a file is found by a search in the way Google's words for `search_files` say; a term
    they do not name is refused, as there."""
    tokens = re.findall(r"'(?:[^'\\]|\\.)*'|\"[^\"]*\"|[()]|<=|>=|!=|=|<|>|[^\s()=<>!]+", query)

    def value_of(token):
        return token.strip("'\"").replace("\\'", "'")

    def term(i):
        if tokens[i].lower() == "not":
            value, i = term(i + 1)
            return not value, i
        if tokens[i] == "(":
            value, i = either(i + 1)
            return value, i + 1
        if tokens[i][0] in "'\"":
            # 'x' in ancestors / readers / writers
            who, of = value_of(tokens[i]), tokens[i + 2] if i + 2 < len(tokens) else ""
            if of not in TERMS:
                raise Wrong(f"Invalid query: unknown query term '{of}'.")
            return (of in ("ancestors",) and who in ("root", f["parentId"])) or any(p["emailAddress"] == who or (who == "me" and p["emailAddress"] == ME) for p in f["permissions"]), i + 3
        name = tokens[i]
        if name not in TERMS:
            raise Wrong(f"Invalid query: unknown query term '{name}'. Supported terms: title, fullText, mimeType, modifiedTime, ...")
        if i + 2 >= len(tokens):
            raise Wrong("Invalid query: a query term is followed by an operator and a value.")
        op, value = tokens[i + 1], value_of(tokens[i + 2])
        held = {"title": f["title"], "fullText": f["title"] + " " + f["words"], "mimeType": f["mimeType"], "modifiedTime": when(f["at"]), "viewedByMeTime": when(f["at"]), "createdTime": when(f["at"]),
                "parentId": f["parentId"], "owner": f["owner"], "creator": f["owner"], "starred": str(f["starred"]).lower(), "trashed": str(f["trashed"]).lower()}.get(name, "")
        value = ME if value == "me" else value
        if op == "contains":
            # (By words, as Drive's index has them.)
            ok = all(w.lower() in held.lower() for w in value.split())
        elif op in ("=", "!="):
            ok = (held.lower() == value.lower()) == (op == "=")
        elif op in ("<", "<=", ">", ">="):
            a, b = held[:19], (value + "T00:00:00")[:19] if len(value) == 10 else value[:19]
            ok = {"<": a < b, "<=": a <= b, ">": a > b, ">=": a >= b}[op]
        else:
            raise Wrong(f"Invalid query: '{op}' is no operator.")
        return ok, i + 3

    def both(i):
        value, i = term(i)
        while i < len(tokens) and tokens[i].lower() == "and":
            more, i = term(i + 1)
            value = value and more
        return value, i

    def either(i):
        value, i = both(i)
        while i < len(tokens) and tokens[i].lower() == "or":
            more, i = both(i + 1)
            value = value or more
        return value, i

    found, i = either(0)
    if i < len(tokens):
        raise Wrong(f"Invalid query: did not expect '{tokens[i]}'.")
    return found and (not f["trashed"] or "trashed" in query)


class Google:
    """One of the two, `gmail` or `drive`, at an address of its own. `calls`: every call taken, as
    (tool, arguments, whether it went well)."""

    def __init__(self, which, world, token=None):
        self.which, self.world, self.token = which, world, token
        self.tools = json.load(open(LISTS))[which]
        self.calls = []
        self.documents = []
        google = self

        class Handler(http.server.BaseHTTPRequestHandler):
            def log_message(self, *a):
                pass

            def answer(self, code, body, headers=()):
                data = json.dumps(body, ensure_ascii=False).encode()
                self.send_response(code)
                self.send_header("Content-Type", "application/json; charset=UTF-8")
                self.send_header("Content-Length", str(len(data)))
                for k, v in headers:
                    self.send_header(k, v)
                self.end_headers()
                self.wfile.write(data)

            def do_GET(self):
                under = "/.well-known/oauth-protected-resource/"
                tool = next((t for t in google.tools if self.path == under + t["name"]), None)
                if tool:
                    google.documents.append(tool["name"])
                    return self.answer(200, {"authorization_servers": ["https://accounts.example/"], "bearer_methods_supported": ["header"], "resource": google.address, "scopes_supported": tool["scopes"]})
                self.answer(404, {"error": "not here"})

            def do_POST(self):
                m = json.loads(self.rfile.read(int(self.headers.get("Content-Length", 0))))
                method, params = m.get("method"), m.get("params") or {}
                if "id" not in m:
                    self.send_response(202)
                    self.send_header("Content-Length", "0")
                    self.end_headers()
                    return
                if method == "initialize":
                    result = {"capabilities": {"tools": {"listChanged": False}}, "protocolVersion": "2025-06-18", "serverInfo": {"name": "StatelessServer", "version": "ESF"}}
                elif method == "tools/list":
                    result = {"tools": [{k: v for k, v in t.items() if k != "scopes"} for t in google.tools]}
                elif method == "tools/call":
                    if google.token and self.headers.get("Authorization") != f"Bearer {google.token}":
                        words = {"content": [{"text": "Request is missing required authentication credential.", "type": "text"}], "isError": True}
                        return self.answer(401, {"id": m["id"], "jsonrpc": "2.0", "result": words}, [("WWW-Authenticate", f'Bearer resource_metadata="http://127.0.0.1:{google.port}/.well-known/oauth-protected-resource/{params.get("name")}"')])
                    result = google.call(params.get("name"), params.get("arguments") or {})
                else:
                    return self.answer(200, {"error": {"code": -32601, "message": "not offered"}, "id": m["id"], "jsonrpc": "2.0"})
                self.answer(200, {"id": m["id"], "jsonrpc": "2.0", "result": result})

        self.server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self.server.daemon_threads = True
        self.port = self.server.server_address[1]
        self.address = f"http://127.0.0.1:{self.port}/mcp/v1"
        threading.Thread(target=self.server.serve_forever, daemon=True).start()

    def stop(self):
        self.server.shutdown()

    def call(self, name, args):
        tool = next((t for t in self.tools if t["name"] == name), None)
        try:
            if tool is None:
                raise Wrong(f"Tool {name} not found")
            schema = tool["inputSchema"]
            for given, value in args.items():
                has = schema.get("properties", {}).get(given)
                if has is None:
                    raise Wrong(f'Invalid JSON payload received. Unknown name "{given}": Cannot find field.')
                kinds = {"string": str, "boolean": bool, "integer": int, "array": list}
                if has.get("type") in kinds and not isinstance(value, kinds[has["type"]]):
                    raise Wrong(f'Invalid value at \'{given}\' (TYPE_{has["type"].upper()}), {json.dumps(value)}')
                if "enum" in has and value not in has["enum"]:
                    raise Wrong(f"Invalid value at '{given}' (TYPE_ENUM), \"{value}\"")
            missing = [r for r in schema.get("required") or [] if not args.get(r)]
            if missing:
                raise Wrong(f"Request contains an invalid argument: {missing[0]} is required.")
            said = getattr(self, name)(args)
        except Wrong as why:
            self.calls.append((name, args, False))
            return {"content": [{"type": "text", "text": str(why)}], "isError": True}
        self.calls.append((name, args, True))
        return {"content": [{"type": "text", "text": json.dumps(said, ensure_ascii=False)}], "structuredContent": said}

    # --- Gmail's tools ---

    def shown(self, m, whole=False):
        out = {"id": m["id"], "threadId": m["threadId"], "sender": m["sender"], "toRecipients": m["to"], "date": when(m["at"]), "subject": m["subject"], "snippet": m["body"].replace("\n", " ")[:90], "labelIds": m["labels"],
               "viewUrl": f"https://mail.example/{m['id']}"}
        if whole:
            out["plaintextBody"] = m["body"]
        return out

    def message(self, args, key="messageId"):
        m = next((m for m in self.world.messages if m["id"] == args.get(key)), None)
        if m is None:
            raise Wrong("Requested entity was not found." if not self.world.thread(args.get(key)) else f"Invalid id value: {args.get(key)} is a thread, not a message.")
        return m

    def of_thread(self, args):
        found = self.world.thread(args.get("threadId"))
        if not found:
            raise Wrong("Requested entity was not found.")
        return found

    def search_threads(self, args):
        found = [m for m in self.world.messages if mail_matches(args.get("query") or "", m, self.world)]
        threads = []
        for thread in dict.fromkeys(m["threadId"] for m in sorted(found, key=lambda m: -m["at"])):
            its = self.world.thread(thread)
            threads.append({"id": thread, "messageCount": len(its), "viewUrl": f"https://mail.example/{thread}", "messages": [self.shown(m) for m in its][-5:]})
        return {"threads": threads[:args.get("pageSize") or 20]} if threads else {}

    def get_thread(self, args):
        its = self.of_thread(args)
        return {"id": args["threadId"], "viewUrl": f"https://mail.example/{args['threadId']}", "messages": [self.shown(m, True) for m in its]}

    def get_message(self, args):
        return self.shown(self.message(args), True)

    def files(self, attachments):
        """Each attachment's content as Google takes it: base64, or the call is refused; all of
        them 25 MB at the most."""
        files = []
        for at, one in enumerate(attachments or []):
            if not isinstance(one, dict) or not isinstance(one.get("content"), str):
                raise Wrong(f"Invalid value at 'attachments[{at}]' (type.googleapis.com/Attachment), {json.dumps(one)[:80]}")
            try:
                data = base64.b64decode(one["content"].replace("-", "+").replace("_", "/"), validate=True)
            except ValueError:
                raise Wrong(f"Invalid value at 'attachments[{at}].content' (TYPE_BYTES), Base64 decoding failed for \"{one['content'][:40]}\"")
            files.append({"filename": one.get("filename", ""), "mimeType": one.get("mimeType", "application/octet-stream"), "bytes": data})
        if sum(len(f["bytes"]) for f in files) > 25_000_000:
            raise Wrong("Request contains an invalid argument: the combined size of attachments exceeds 25MB.")
        return files

    def sent(self, to, subject, body, thread=None, attachments=(), files=None):
        if not to:
            raise Wrong("Recipient address required.")
        for one in to:
            if not re.search(r"[^\s@<]+@[^\s@>]+\.[^\s@>]+", one):
                raise Wrong(f"Invalid To header: {one}")
        files = self.files(attachments) if files is None else files
        m = {"id": self.world.new_id("m"), "threadId": thread or self.world.new_id("t"), "at": time.time(), "sender": f"Sam Porter <{ME}>", "to": to, "subject": subject, "body": body, "labels": ["SENT"], "attachments": files}
        self.world.messages.append(m)
        return {"id": m["id"], "threadId": m["threadId"], "viewUrl": f"https://mail.example/{m['id']}"}

    def reply(self, args):
        m = self.message(args)
        if not (args.get("body") or args.get("htmlBody")):
            raise Wrong("Request contains an invalid argument: body or htmlBody is required.")
        return self.sent(args.get("to") or [m["sender"]], "Re: " + m["subject"], args.get("body") or args["htmlBody"], m["threadId"])

    def forward(self, args):
        m = self.message(args)
        return self.sent(args.get("to") or [], "Fwd: " + m["subject"], (args.get("forwardText") or "") + "\n" + m["body"])

    def send_message(self, args):
        if args.get("draftId"):
            d = next((d for d in self.world.drafts if d["id"] == args["draftId"]), None)
            if d is None:
                raise Wrong("Requested entity was not found.")
            return self.sent(d["toRecipients"], d["subject"], d["plaintextBody"], files=d.get("attachments", []))
        thread = args.get("replyThreadId") or (self.message(args, "replyToMessageId")["threadId"] if args.get("replyToMessageId") else None)
        return self.sent((args.get("to") or []) + (args.get("cc") or []) + (args.get("bcc") or []), args.get("subject", ""), args.get("body") or args.get("htmlBody") or "", thread, args.get("attachments"))

    def create_draft(self, args):
        if args.get("replyToMessageId"):
            self.message(args, "replyToMessageId")
        d = {"id": self.world.new_id("d"), "threadId": self.world.new_id("t"), "toRecipients": args.get("to") or [], "subject": args.get("subject", ""), "plaintextBody": args.get("body") or args.get("htmlBody") or "",
             "attachments": self.files(args.get("attachments"))}
        self.world.drafts.append(d)
        return {"id": d["id"], "threadId": d["threadId"], "viewUrl": f"https://mail.example/{d['id']}"}

    def update_draft(self, args):
        d = next((d for d in self.world.drafts if d["id"] == args["draftId"]), None)
        if d is None:
            raise Wrong("Requested entity was not found.")
        d.update({k: v for k, v in {"toRecipients": args.get("to"), "subject": args.get("subject"), "plaintextBody": args.get("body")}.items() if v})
        return {"id": d["id"], "threadId": d["threadId"]}

    def shown_draft(self, d):
        """A draft as Gmail shows it: its attachments by their names and kinds, not their bytes."""
        return dict(d, attachments=[{"filename": f["filename"], "mimeType": f["mimeType"], "size": len(f["bytes"])} for f in d.get("attachments", [])])

    def list_drafts(self, args):
        return {"drafts": [self.shown_draft(d) for d in self.world.drafts]} if self.world.drafts else {}

    def get_draft(self, args):
        d = next((d for d in self.world.drafts if d["id"] == args["draftId"]), None)
        if d is None:
            raise Wrong("Requested entity was not found.")
        return self.shown_draft(d)

    def list_labels(self, args):
        return {"labels": [{"labelId": k, "name": v, "labelType": "USER" if k.startswith("Label_") else "SYSTEM"} for k, v in self.world.labels.items()]}

    def change(self, messages, add=(), remove=()):
        for l in list(add) + list(remove):
            if l not in self.world.labels:
                raise Wrong(f"Invalid label: {l}")
        for m in messages:
            m["labels"] = [l for l in m["labels"] if l not in remove] + [l for l in add if l not in m["labels"]]
        return {}

    label_thread = lambda self, a: self.change(self.of_thread(a), add=a["labelIds"])
    unlabel_thread = lambda self, a: self.change(self.of_thread(a), remove=a["labelIds"])
    label_message = lambda self, a: self.change([self.message(a)], add=a["labelIds"])
    unlabel_message = lambda self, a: self.change([self.message(a)], remove=a["labelIds"])
    update_message_labels = lambda self, a: self.change([self.message(a)], a.get("addLabelIds") or [], a.get("removeLabelIds") or [])
    trash_thread = lambda self, a: self.change(self.of_thread(a), ["TRASH"], ["INBOX"])
    untrash_thread = lambda self, a: self.change(self.of_thread(a), remove=["TRASH"])
    trash_message = lambda self, a: self.change([self.message(a)], ["TRASH"], ["INBOX"])
    untrash_message = lambda self, a: self.change([self.message(a)], remove=["TRASH"])
    mark_thread_spam = lambda self, a: self.change(self.of_thread(a), ["SPAM"], ["INBOX"])
    unmark_thread_spam = lambda self, a: self.change(self.of_thread(a), remove=["SPAM"])
    mark_message_spam = lambda self, a: self.change([self.message(a)], ["SPAM"], ["INBOX"])
    unmark_message_spam = lambda self, a: self.change([self.message(a)], remove=["SPAM"])
    apply_sensitive_thread_label = lambda self, a: self.change(self.of_thread(a), [a["labelOption"]], ["INBOX"])
    apply_sensitive_message_label = lambda self, a: self.change([self.message(a)], [a["labelOption"]], ["INBOX"])

    def create_label(self, args):
        if args["displayName"].lower() in [v.lower() for v in self.world.labels.values()]:
            raise Wrong("Label name exists or conflicts")
        made = f"Label_{len(self.world.labels)}"
        self.world.labels[made] = args["displayName"]
        return {"labelId": made, "name": args["displayName"], "labelType": "USER"}

    def update_label(self, args):
        if args["labelId"] not in self.world.labels:
            raise Wrong("Requested entity was not found.")
        self.world.labels[args["labelId"]] = args.get("displayName") or self.world.labels[args["labelId"]]
        return {"labelId": args["labelId"], "name": self.world.labels[args["labelId"]]}

    def create_filter(self, args):
        for part, known in (("criteria", ("from", "to", "subject", "containWords", "doesNotContainWords", "query", "hasAttachment", "size", "sizeComparison")), ("action", ("addLabelIds", "removeLabelIds"))):
            wrong = [k for k in args[part] if k not in known]
            if wrong:
                raise Wrong(f'Invalid JSON payload received. Unknown name "{wrong[0]}" at \'{part}\': Cannot find field.')
        for l in args["action"].get("addLabelIds") or []:
            if l not in self.world.labels:
                raise Wrong(f"Invalid label: {l}")
        self.world.filters.append({"id": self.world.new_id("filter"), "criteria": args["criteria"], "action": args["action"]})
        return self.world.filters[-1]

    def list_filters(self, args):
        return {"filters": self.world.filters} if self.world.filters else {}

    # --- Drive's tools ---

    def file(self, args):
        f = next((f for f in self.world.files if f["id"] == args.get("fileId")), None)
        if f is None:
            raise Wrong(f"File not found: {args.get('fileId')}.")
        return f

    def about(self, f):
        return {"id": f["id"], "title": f["title"], "mimeType": f["mimeType"], "modifiedTime": when(f["at"]), "owner": f["owner"], "parentId": f["parentId"], "contentSnippet": f["words"][:120], "viewUrl": f"https://drive.example/{f['id']}"}

    def search_files(self, args):
        found = [f for f in self.world.files if drive_matches(args["query"], f)] if args.get("query") else [f for f in self.world.files if not f["trashed"]]
        return {"files": [self.about(f) for f in sorted(found, key=lambda f: -f["at"])[:args.get("pageSize") or 10]]} if found else {}

    def list_recent_files(self, args):
        return {"files": [self.about(f) for f in sorted((f for f in self.world.files if not f["trashed"]), key=lambda f: -f["at"])[:args.get("pageSize") or 10]]}

    def read_file_content(self, args):
        f = self.file(args)
        return {"title": f["title"], "viewUrl": f"https://drive.example/{f['id']}", "fileContent": f["words"]}

    def download_file_content(self, args):
        f = self.file(args)
        kind = args.get("exportMimeType") or ("text/csv" if f["mimeType"] == SHEET else "text/plain" if f["mimeType"].startswith("application/vnd.google") else f["mimeType"])
        return {"content": base64.b64encode(f.get("bytes") or f["words"].encode()).decode(), "id": f["id"], "mimeType": kind, "title": f["title"]}

    def get_file_metadata(self, args):
        return self.about(self.file(args))

    def get_file_permissions(self, args):
        return {"permissions": self.file(args)["permissions"]}

    def create_file(self, args):
        kind = args.get("contentMimeType") or args.get("mimeType") or ""
        words = args.get("textContent") or ""
        if (words or args.get("base64Content")) and not kind:
            raise Wrong("Request contains an invalid argument: contentMimeType is required when content is provided.")
        f = {"id": self.world.new_id("f"), "title": args["title"], "mimeType": DOC if kind == "text/plain" and not args.get("disableConversionToGoogleType") else kind or "application/octet-stream", "at": time.time(), "words": words,
             "owner": ME, "starred": False, "trashed": False, "parentId": args.get("parentId") or "root", "permissions": []}
        self.world.files.append(f)
        return self.about(f)

    def copy_file(self, args):
        f = dict(self.file(args), id=self.world.new_id("f"), at=time.time())
        f["title"] = args.get("title") or "Copy of " + f["title"]
        self.world.files.append(f)
        return self.about(f)

    def update_file(self, args):
        f = self.file(args)
        f.update({k: args[k] for k in ("title", "starred", "parentId") if k in args})
        return self.about(f)

    def upload_file_revision(self, args):
        f = self.file(args)
        f["words"] = args.get("textContent") or f["words"]
        return {"id": "r-2"}

    def trash_file(self, args):
        self.file(args)["trashed"] = True
        return {}

    def share_file(self, args):
        f = self.file(args)
        if args["role"] not in ("reader", "commenter", "writer", "organizer", "fileOrganizer"):
            raise Wrong(f"Invalid role: {args['role']}")
        if bool(args.get("emailAddress")) + bool(args.get("chatSpaceId")) + bool(args.get("permissionId")) != 1:
            raise Wrong("Exactly one of emailAddress, chatSpaceId, or permissionId must be provided.")
        f["permissions"].append({"id": self.world.new_id("p"), "emailAddress": args.get("emailAddress") or args.get("permissionId"), "role": args["role"], "type": "user"})
        return {"shareableLink": f"https://drive.example/{f['id']}"} if args.get("permissionId") else {}

    def list_file_revisions(self, args):
        return {"revisions": [{"id": "r-1", "modifiedTime": when(self.file(args)["at"])}]}

    list_shared_drives = lambda self, a: {}
    request_access = lambda self, a: {"status": "sent"}
    add_comment_reply = lambda self, a: {"replyId": "reply-1"}
    resolve_comment_thread = lambda self, a: {}

    def get_shared_drive_metadata(self, args):
        raise Wrong("Shared drive not found.")


if __name__ == "__main__":
    world = World()
    both = [Google("gmail", world), Google("drive", world)]
    print("\n".join(f"{g.which} {g.address}" for g in both), flush=True)
    try:
        threading.Event().wait()
    except KeyboardInterrupt:
        sys.exit(0)
