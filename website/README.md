# spatiand.com

The project's website: plain files, built by one Python script, with no CMS and nothing running on
the server.

    python3 website/build.py            # build into website/public
    python3 website/build.py serve      # ...and look at it on http://localhost:8377
    python3 website/build.py deploy     # ...and rsync it to root@silentelephant:/var/www/virtual/spatiand.com/

| | |
|---|---|
| `pages/*.html` | One file a page. A few `key: value` lines between two `---` (title, description, path, nav), then the page's HTML. |
| `apps.py` | The nine application pages and their index, as data. |
| `journal/*.html` | The journal's entries (below). |
| `src/` | What is copied to `/assets/`: `css/site.css`, `js/` (the room is `room.js`, where it is put on pages `rooms.js`, the small explainers `demos.js`), `img/`, `fonts/`. |
| `tools/shots.py` | Copies photographs from the headless room into `src/img`. |
| `public/` | The built site. Not kept in git. |

## Adding an entry to the journal

1. Copy `journal/_template.html` to `journal/YYYY-MM-DD-a-short-name.html`. The date in the name
   is the entry's date; the rest becomes its address, `/journal/a-short-name/`.
2. Set `title`, `summary` and `section`: `news`, `history` or `why`.
3. Write the entry as HTML under the second `---`. Pictures go in `src/img/journal/`.
4. `python3 website/build.py deploy`.

The list at `/journal/`, the three sections' lists, the feed (`/journal/feed.xml`) and the sitemap
are made again from the files each time. A file whose name starts with `_` is left out.

Optional lines in the head:

- `draft: 1` -- the entry is built at its address so it can be read on the real site, but no list, feed,
  sitemap or `llms.txt` names it, search engines are told not to index it, and IndexNow is not told.
  Delete the line and deploy to publish it (and set `date` to the day it goes out).
- `head:` -- the title tabs and search engines show, when the heading on the page is shorter.
- `author:` (and `author_url:`) -- the person the entry is by: "By ..." beside the date, and the author
  in its schema.org data.
- `image:` -- the picture shown when the entry is shared.

`journal/_notes/` holds interviews and notes behind entries. It is never built or deployed, and git
ignores it: it can hold what the owner said only for the writing.

## The pictures

Every picture of an application is the application, photographed in Spatiand's headless room
(`SPATIAND_BACKEND=snapshot`, with `SPATIAND_CLIENT` and `SPATIAND_STEPS`) against a made-up home
folder, never the owner's. The photographs and films inside them were generated for the purpose.
The room on the home page is a simulation (three.js); its window frames, launcher and surroundings
are modelled on the real ones. Spati in it is the real one: its figure, made by the room's own code
and written small for the page by `tools/figure.py`, lit as the room lights it.

## The server

Apache on silentelephant serves `/var/www/virtual/spatiand.com/` as it is, behind Cloudflare, which
does the HTTPS and the compression. `three.module.min.js` (MIT) and Space Grotesk (OFL) are served
from the site itself, and nothing of ours is loaded from anywhere else. Cloudflare puts one script of
its own into the pages on their way out, its count of visits (Web Analytics, `beacon.min.js`): that is
a setting of the owner's account there, and in none of these files.

Cloudflare keeps a picture for four hours by its address, so `build.py` puts a number made from the
picture's own bytes behind every one (`spati.json?v=...`): a changed picture has a new address and is
seen at once. In `src/` and `pages/` the addresses are written without it.

## At the next release

Two sentences say that the release of 2026-12-12 still has Pixel in Spati's place: in
`pages/install.html` (under "Which download is for you") and in `apps.py` (SpatiPal's "Spati, and
pals of your own"). Both go when a release with Spati is out.

Two more say that it has no objects of Dolby Atmos and DTS:X: in `pages/room.html` ("A place for each
object") and in `pages/spatiand-sound.html` ("In Spatiand", which also says that SpatiMesh is to follow).
They go with the release that has them.

## Being found

- Every page's `title:` carries the words people search for (XREAL glasses, Steam Deck, Beam Pro, Mac); an
  application's is its `head` in `apps.py`. The page's own heading stays as it is written in the body.
- `build.py` writes what each page is in schema.org terms (the program, an application, a journal entry, the
  way down to it), the sitemap with dates, `llms.txt` for AI crawlers, and the share-card tags.
- `deploy` tells IndexNow (Bing and the engines that draw on it) which pages changed since the last deploy;
  what was sent is kept in `.deployed.json`. `python3 build.py deploy quiet` deploys without telling.
- The server sends `404.html` for a missing page: `ErrorDocument 404 /404.html` in
  `/etc/httpd/conf.d/spatiand.com.conf` (the file as it was is `/root/spatiand.com.conf.before-404`).
- Not done from here, the owner's accounts: Google Search Console and Bing Webmaster Tools (verify the domain
  by a DNS record, submit `/sitemap.xml`).
