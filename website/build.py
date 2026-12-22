#!/usr/bin/env python3
"""Builds spatiand.com into website/public -- plain files, nothing to run on the server.

    python3 website/build.py            build
    python3 website/build.py serve      build, then serve it at http://localhost:8377
    python3 website/build.py deploy     build, then rsync to the web server

Pages are website/pages/*.html and the journal's entries website/journal/*.html: a few lines of
"key: value" between two lines of ---, then the page's own HTML. See website/README.md.
"""
import datetime, functools, hashlib, html, json, os, re, shutil, subprocess, sys, urllib.request
from pathlib import Path

HERE = Path(__file__).resolve().parent
OUT = HERE / "public"
SITE = "https://spatiand.com"
DEPLOY = "root@silentelephant:/var/www/virtual/spatiand.com/"
REPO = "https://github.com/peprasetya/spatiand"

sys.path.insert(0, str(HERE))
from apps import APPS, app_page, apps_index  # noqa: E402

NAV = [("room", "/room/", "The room"), ("apps", "/apps/", "Apps"), ("remote", "/remote/", "Other computers"),
       ("systems", "/systems/", "Systems"), ("ai", "/ai/", "AI"), ("journal", "/journal/", "Journal"), ("testers", "/testers/", "Testers")]
# IndexNow (Bing, and the engines that draw on it): the key is public by design, served at /<key>.txt.
INDEXNOW_KEY = "fa16b4ad156d98854b395f03174f0dbc"
SOFTWARE = {"@type": "SoftwareApplication", "name": "Spatiand", "applicationCategory": "DesktopEnhancementApplication",
            "operatingSystem": "SteamOS, Linux, Android (XREAL Beam Pro), macOS", "url": SITE + "/", "image": SITE + "/assets/img/og.jpg",
            "description": "A 3D spatial desktop for XREAL glasses: a Wayland compositor that hangs windows on a sphere round you, with its own applications.",
            "license": "https://opensource.org/license/mit", "isAccessibleForFree": True, "codeRepository": REPO,
            "offers": {"@type": "Offer", "price": "0", "priceCurrency": "USD"}}


def ld(meta, title, desc, url, image):
    """What the page is, said to search engines (schema.org): the site and the program on the home page, a program
    on an application's page, an article on a journal entry, and the way down to it on every page below the top."""
    things, path = [], meta.get("path", "")
    if meta.get("home"):
        things += [{"@type": "WebSite", "name": "Spatiand", "url": SITE + "/", "description": desc}, SOFTWARE]
    if meta.get("app"):
        a = meta["app"]
        things.append({"@type": "SoftwareApplication", "name": a["name"], "description": a["one"], "url": url, "image": image,
                       "applicationCategory": {"spatimesh": "BrowserApplication", "spatireel": "MultimediaApplication", "spatiloupe": "MultimediaApplication", "spatikey": "SecurityApplication", "spatiworld": "GameApplication", "spatiquake": "GameApplication"}.get(a["id"], "UtilitiesApplication"), "operatingSystem": SOFTWARE["operatingSystem"],
                       "isAccessibleForFree": True, "offers": SOFTWARE["offers"], "isPartOf": {"@type": "SoftwareApplication", "name": "Spatiand", "url": SITE + "/"}})
    if meta.get("date"):
        author = ({"@type": "Person", "name": meta["author"], **({"url": meta["author_url"]} if meta.get("author_url") else {})}
                  if meta.get("author") else {"@type": "Organization", "name": "Spatiand", "url": SITE + "/"})
        things.append({"@type": "BlogPosting", "headline": meta.get("headline", meta["title"]), "description": desc, "datePublished": meta["date"], "dateModified": meta.get("updated", meta["date"]),
                       "url": url, "mainEntityOfPage": url, "image": image, "articleSection": SECTIONS.get(meta.get("section"), "News"),
                       "author": author, "publisher": {"@type": "Organization", "name": "Spatiand", "url": SITE + "/", "logo": SITE + "/assets/img/spatiand.svg"}})
    parts = [p for p in path.split("/") if p]
    if parts and not path.endswith(".html"):
        names = {"apps": "Applications", "journal": "Journal", **SECTIONS}
        short = {"install": "Install", **{k: label for k, _, label in NAV}}
        crumbs = [{"@type": "ListItem", "position": 1, "name": "Spatiand", "item": SITE + "/"}]
        for i, p in enumerate(parts):
            last = i == len(parts) - 1
            crumbs.append({"@type": "ListItem", "position": i + 2, "name": (meta.get("crumb") or (short.get(parts[0]) if len(parts) == 1 else None) or title) if last else names.get(p, p), "item": f"{SITE}/{'/'.join(parts[:i + 1])}/"})
        things.append({"@type": "BreadcrumbList", "itemListElement": crumbs})
    if not things:
        return ""
    return '<script type="application/ld+json">' + json.dumps({"@context": "https://schema.org", "@graph": things}, ensure_ascii=False).replace("</", "<\\/") + "</script>"


SECTIONS = {"news": "News", "history": "History", "why": "Why"}
SECTION_SAYS = {
    "news": "What changed, and when.",
    "history": "How the room came to be what it is.",
    "why": "The reasons behind the decisions: why a room, why Wayland, why one core.",
}


def parse(path):
    text = path.read_text(encoding="utf-8")
    meta = {}
    if text.startswith("---"):
        _, head, text = text.split("---", 2)
        for line in head.strip().splitlines():
            if ":" in line:
                k, v = line.split(":", 1)
                meta[k.strip()] = v.strip()
    return meta, text.strip()


def layout(meta, body):
    title = meta.get("title", "Spatiand")
    full = title if meta.get("home") else f"{title} · Spatiand"
    desc = html.escape(meta.get("description", "A 3D spatial desktop: windows hung round you, seen through glasses."), quote=True)
    path = meta.get("path", "")
    url = f"{SITE}/{path}"
    nav = "".join(f'<a href="{href}"{" aria-current=\"page\"" if meta.get("nav") == key else ""}>{label}</a>' for key, href, label in NAV)
    image = meta.get("image", "/assets/img/og.jpg")
    size = '<meta property="og:image:width" content="1200">\n<meta property="og:image:height" content="630">\n' if image == "/assets/img/og.jpg" else ""
    when = f'<meta property="article:published_time" content="{meta["date"]}">\n' if meta.get("date") else ""
    robots = '<meta name="robots" content="noindex">\n' if meta.get("hidden") else ""
    data = ld(meta, title, html.unescape(desc), url, SITE + image)
    return f"""<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1, viewport-fit=cover">
<title>{html.escape(full)}</title>
<meta name="description" content="{desc}">
<link rel="canonical" href="{url}">
<meta property="og:type" content="{'article' if meta.get('date') else 'website'}">
<meta property="og:title" content="{html.escape(full, quote=True)}">
<meta property="og:description" content="{desc}">
<meta property="og:url" content="{url}">
<meta property="og:site_name" content="Spatiand">
<meta property="og:image" content="{SITE}{image}">
{size}{when}{robots}<meta name="twitter:card" content="summary_large_image">
<meta name="twitter:title" content="{html.escape(full, quote=True)}">
<meta name="twitter:description" content="{desc}">
<meta name="twitter:image" content="{SITE}{image}">
<meta name="theme-color" content="#08090f">
<link rel="icon" href="/assets/img/spatiand.svg" type="image/svg+xml">
<link rel="alternate" type="application/rss+xml" title="Spatiand journal" href="/journal/feed.xml">
<link rel="preload" href="/assets/fonts/space-grotesk.woff2" as="font" type="font/woff2" crossorigin>
<link rel="stylesheet" href="/assets/css/site.css?v={VERSION}">
<script type="module" src="/assets/js/site.js?v={VERSION}"></script>
{data}
</head>
<body class="{meta.get('class', '')}">
<a class="skip" href="#main">Skip to the page</a>
<header class="top"><div class="top-in">
  <a class="brand" href="/"><img src="/assets/img/spatiand.svg" alt="" width="30" height="30">Spatiand</a>
  <nav class="nav" id="nav" aria-label="Pages">{nav}<a class="cta" href="/install/"{' aria-current="page"' if meta.get('nav') == 'install' else ''}>Install</a></nav>
  <button class="burger" aria-label="Pages" aria-controls="nav" aria-expanded="false"><svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"><path d="M4 7h16M4 12h16M4 17h16"/></svg></button>
</div></header>
<main id="main">
{body}
</main>
<footer><div class="wrap">
  <div class="cols">
    <div><a class="brand" href="/"><img src="/assets/img/spatiand.svg" alt="" width="30" height="30">Spatiand</a>
      <p style="margin-top:14px">A 3D spatial desktop for XREAL glasses, on the Steam Deck, the XREAL Beam Pro and the Mac. Built by one person, with AI writing the code. It is early, and it is used every day.</p></div>
    <div><h4>The room</h4><a href="/room/">What it does</a><a href="/room/#inside">Step inside</a><a href="/remote/">Other computers</a><a href="/systems/">Three systems</a><a href="/ai/">Dictation and the assistant</a></div>
    <div><h4>Apps</h4>{''.join(f'<a href="/apps/{a["id"]}/">{a["name"]}</a>' for a in APPS)}</div>
    <div><h4>Project</h4><a href="/install/">Install</a><a href="/testers/">Testers wanted</a><a href="/journal/">Journal</a><a href="{REPO}">Source on GitHub</a><a href="https://aether.ing/hemera">hemera</a></div>
  </div>
  <div class="fine"><span>Spatiand's own code is MIT. SpatiMesh, as built, is GPL-3.0. Others' parts keep their licences.</span><span>Pictures of the applications are the applications, photographed in Spatiand's headless room.</span></div>
</div></footer>
</body>
</html>
"""


@functools.lru_cache(None)
def number(name):
    """A number made from what is in one of `src`'s files, for its address; none for a name that is no file."""
    f = HERE / "src" / name
    return f"?v={int(hashlib.sha256(f.read_bytes()).hexdigest()[:8], 16)}" if f.is_file() else ""


def stamp(text):
    """Every picture's address with its number. Browsers and Cloudflare keep a file for four hours by its address: one
    changed under the name it had would be the old one to them, beside words that speak of the new."""
    return re.sub(r"(/assets/|\.\./)(img/[\w./-]+\.\w+)(?![\w?])", lambda m: m.group(0) + number(m.group(2)), text)


def write(path, text):
    target = OUT / path
    if path.endswith("/") or path == "":
        target = target / "index.html"
    target.parent.mkdir(parents=True, exist_ok=True)
    target.write_text(stamp(text) if target.suffix == ".html" else text, encoding="utf-8")


def journal():
    """The journal: every entry a page, a list of all of them, one per section, and a feed."""
    entries = []
    for f in sorted((HERE / "journal").glob("*.html")):
        if f.name.startswith("_"):
            continue
        meta, body = parse(f)
        slug = re.sub(r"^\d{4}-\d{2}-\d{2}-", "", f.stem)
        meta.setdefault("date", f.stem[:10])
        meta["slug"], meta["path"], meta["nav"] = slug, f"journal/{slug}/", "journal"
        meta.setdefault("section", "news")
        meta.setdefault("description", meta.get("summary", ""))
        if meta.get("draft"):  # built at its address to be read before it is published, but listed nowhere and not indexed
            meta["hidden"] = "1"
        entries.append((meta, body))
    entries.sort(key=lambda e: e[0]["date"], reverse=True)

    def nice(d):
        return datetime.date.fromisoformat(d).strftime("%-d %B %Y")

    for meta, body in entries:
        by = f'<span>By {meta["author"]}</span>' if meta.get("author") else ""
        page = f"""<article class="entry"><header class="narrow"><div class="meta"><a class="pill ok" href="/journal/{meta['section']}/">{SECTIONS[meta['section']]}</a><time datetime="{meta['date']}">{nice(meta['date'])}</time>{by}</div>
<h1>{meta['title']}</h1><p class="lede">{meta.get('summary', '')}</p></header>
<div class="narrow prose">{body}</div>
<div class="narrow" style="margin-top:60px"><a class="btn" href="/journal/">All of the journal</a></div></article>"""
        # `head:` is the title search engines and tabs show, when the heading on the page is shorter
        write(meta["path"], layout({**meta, "title": meta.get("head", meta["title"]), "headline": meta["title"], "crumb": meta["title"]}, page))
        if not meta.get("draft"):
            DATES[meta["path"]] = meta.get("updated", meta["date"])
    entries = [e for e in entries if not e[0].get("draft")]

    def listing(section=None):
        tabs = f'<a href="/journal/"{"" if section else " aria-current=\"page\""}>Everything</a>' + "".join(
            f'<a href="/journal/{k}/"{" aria-current=\"page\"" if section == k else ""}>{v}</a>' for k, v in SECTIONS.items())
        chosen = [e for e in entries if not section or e[0]["section"] == section]
        if chosen:
            rows = "".join(f"""<a class="post glass rv" href="/{m['path']}"><time datetime="{m['date']}">{nice(m['date'])}</time><div><span class="kind">{SECTIONS[m['section']]}</span><h3>{m['title']}</h3><p>{m.get('summary', '')}</p></div></a>""" for m, _ in chosen)
            rows = f'<div class="posts" data-stagger>{rows}</div>'
        else:
            rows = '<div class="empty">Nothing here yet. It is being written.</div>'
        says = SECTION_SAYS[section] if section else "News of the project, its history, and the reasons behind its decisions."
        head = SECTIONS[section] if section else "Journal"
        body = f"""<section class="page-head"><div class="wrap"><span class="eyebrow">Journal</span><h1>{head}</h1><p class="lede">{says}</p></div></section>
<section style="padding-top:0"><div class="wrap" style="max-width:900px"><nav class="tabs" aria-label="Sections">{tabs}</nav>{rows}
<p class="small muted" style="margin-top:28px">Follow it with a feed reader: <a href="/journal/feed.xml">/journal/feed.xml</a></p></div></section>"""
        path = f"journal/{section}/" if section else "journal/"
        write(path, layout({"title": head if section else "Journal", "description": says, "path": path, "nav": "journal"}, body))

    listing()
    for k in SECTIONS:
        listing(k)
    items = "".join(f"""<item><title>{html.escape(m['title'])}</title><link>{SITE}/{m['path']}</link><guid>{SITE}/{m['path']}</guid>
<pubDate>{datetime.datetime.fromisoformat(m['date']).strftime('%a, %d %b %Y 00:00:00 +0000')}</pubDate><category>{SECTIONS[m['section']]}</category><description>{html.escape(m.get('summary', ''))}</description></item>""" for m, _ in entries)
    write("journal/feed.xml", f"""<?xml version="1.0" encoding="UTF-8"?><rss version="2.0"><channel><title>Spatiand journal</title><link>{SITE}/journal/</link><description>News, history and reasons from the Spatiand project.</description>{items}</channel></rss>""")
    return [m for m, _ in entries]


def llms(entries):
    """A plain summary of the site for AI crawlers and assistants (llmstxt.org)."""
    out = ["# Spatiand", "", "> " + SOFTWARE["description"] + " It runs on the Steam Deck and other Linux, the XREAL Beam Pro and the Mac, from one core codebase. Open source (MIT; its browser SpatiMesh is GPL-3.0). Built by one person, with AI writing the code; early, used daily, and tested on one set of hardware.", "",
           "## Pages", ""]
    for f in sorted((HERE / "pages").glob("*.html")):
        m, _ = parse(f)
        if not m.get("hidden"):
            out.append(f"- [{m['title']}]({SITE}/{m.get('path', '')}): {m.get('description', '')}")
    out += ["", "## Applications", ""] + [f"- [{a['name']}]({SITE}/apps/{a['id']}/): {a['what']}. {a['one']}" for a in APPS]
    out += ["", "## Journal", ""] + [f"- [{m['title']}]({SITE}/{m['path']}) ({m['date']}): {m.get('summary', '')}" for m in entries]
    out += ["", "## Source", "", f"- [GitHub]({REPO})", "- [hemera, the model router its AI functions use](https://aether.ing/hemera)", ""]
    return "\n".join(out)


def indexnow():
    """Tell IndexNow which pages changed since the last deploy, so they are fetched in minutes, not days. A page is
    its text without the stamp on its assets; what was sent last is kept beside this file."""
    seen_at = HERE / ".deployed.json"
    seen = json.loads(seen_at.read_text()) if seen_at.exists() else {}
    now = {}
    for f in sorted(OUT.rglob("index.html")):
        text = f.read_text(encoding="utf-8")
        if 'name="robots" content="noindex"' in text:  # a draft, or a page kept out of search
            continue
        path = str(f.parent.relative_to(OUT)).replace(".", "") + "/"
        now["" if path == "/" else path] = hashlib.sha256(re.sub(r"\?v=\d+", "", text).encode()).hexdigest()
    changed = [p for p, h in now.items() if seen.get(p) != h]
    if not changed:
        print("IndexNow: nothing changed")
        return
    body = json.dumps({"host": "spatiand.com", "key": INDEXNOW_KEY, "keyLocation": f"{SITE}/{INDEXNOW_KEY}.txt", "urlList": [f"{SITE}/{p}" for p in changed]}).encode()
    try:
        r = urllib.request.urlopen(urllib.request.Request("https://api.indexnow.org/indexnow", body, {"Content-Type": "application/json; charset=utf-8"}), timeout=20)
        print(f"IndexNow: told of {len(changed)} page(s), answered {r.status}")
        seen_at.write_text(json.dumps(now, indent=0))
    except Exception as e:  # the deploy stands; the pages are told of next time
        print("IndexNow: not told:", e)


DATES = {}


def day(f):
    """The day a page last changed: that of its last commit, or the file's own while what it says is in no commit.
    (A file's time alone is when its checkout was made: from a new worktree every page said it had changed that day.)"""
    git = lambda *a: subprocess.run(["git", *a, "--", str(f)], cwd=HERE, capture_output=True, text=True).stdout.strip()
    kept = git("log", "-1", "--format=%cs")
    return kept if kept and not git("status", "--porcelain") else datetime.date.fromtimestamp(f.stat().st_mtime).isoformat()


def build():
    global VERSION
    VERSION = datetime.datetime.now().strftime("%m%d%H%M")
    if OUT.exists():
        shutil.rmtree(OUT)
    shutil.copytree(HERE / "src", OUT / "assets")
    for js in (OUT / "assets" / "js").glob("*.js"):
        if js.name.startswith("three."):
            continue
        said = re.sub(r"(['\"])\./(room|rooms|demos)\.js(['\"])", lambda m: f"{m.group(1)}./{m.group(2)}.js?v={VERSION}{m.group(3)}", js.read_text(encoding="utf-8"))
        js.write_text(stamp(said.replace("IMG + '", "'/assets/img/")), encoding="utf-8")
    css = OUT / "assets" / "css" / "site.css"
    css.write_text(stamp(css.read_text(encoding="utf-8")), encoding="utf-8")
    paths = []
    for f in sorted((HERE / "pages").glob("*.html")):
        meta, body = parse(f)
        DATES[meta.get("path", "")] = day(f)
        write(meta.get("path", ""), layout(meta, body) if not meta.get("raw") else body)
        if not meta.get("hidden"):
            paths.append(meta.get("path", ""))
    write("apps/", layout({"title": "The applications: a browser, files, a terminal, films and more for XREAL glasses", "crumb": "Applications", "description": "Spatiand's own applications: a browser, files, a terminal, films, pictures, an assistant and passwords, and two worlds to stand in.", "path": "apps/", "nav": "apps"}, apps_index()))
    paths.append("apps/")
    for a in APPS:
        write(f"apps/{a['id']}/", layout({"title": a.get("head", a["name"]), "crumb": a["name"], "description": a["one"], "path": f"apps/{a['id']}/", "nav": "apps", "app": a, **({"image": "/assets/img/" + a["shot"][0]} if a.get("shot") else {})}, app_page(a)))
        paths.append(f"apps/{a['id']}/")
    entries = journal()
    paths += ["journal/"] + [f"journal/{k}/" for k in SECTIONS] + [m["path"] for m in entries]
    write("sitemap.xml", '<?xml version="1.0" encoding="UTF-8"?><urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9">' + "".join(f"<url><loc>{SITE}/{p}</loc><lastmod>{DATES.get(p, day(HERE / 'apps.py') if p.startswith('apps/') else (entries[0]['date'] if entries else day(HERE / 'build.py')))}</lastmod></url>" for p in paths) + "</urlset>")
    write(f"{INDEXNOW_KEY}.txt", INDEXNOW_KEY)
    write("llms.txt", llms(entries))
    write("robots.txt", f"User-agent: *\nAllow: /\nSitemap: {SITE}/sitemap.xml\n")
    print(f"built {len(paths)} pages into {OUT}")


if __name__ == "__main__":
    build()
    if "serve" in sys.argv:
        os.chdir(OUT)
        subprocess.run([sys.executable, "-m", "http.server", "8377"])
    if "deploy" in sys.argv:
        subprocess.run(["rsync", "-az", "--delete", "--chown=apache:apache", "-e", "ssh", f"{OUT}/", DEPLOY], check=True)
        print("deployed to", DEPLOY)
        if "quiet" not in sys.argv:
            indexnow()
