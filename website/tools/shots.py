#!/usr/bin/env python3
"""Copies the headless room's photographs into the site, as JPEGs. usage: shots.py SHOTS_DIR GEN_DIR"""
import sys
from pathlib import Path
from PIL import Image
shots, gen = Path(sys.argv[1]), Path(sys.argv[2])
out = Path(__file__).resolve().parent.parent / "src" / "img"
def put(src, dst, width=None, q=86):
    if not src.exists(): print("missing", src.name); return
    im = Image.open(src).convert("RGB")
    if width and im.width > width: im = im.resize((width, round(im.height * width / im.width)), Image.LANCZOS)
    (out / dst).parent.mkdir(parents=True, exist_ok=True); im.save(out / dst, quality=q, optimize=True, progressive=True); print(dst, im.size, (out / dst).stat().st_size // 1024, "KB")
W = {"quill-win": "win/spatiquill.jpg", "key-win": "win/spatikey.jpg", "pal-win": "win/spatipal.jpg", "shelf-win": "win/spatishelf.jpg", "shelf-pics-win": "win/spatishelf-pictures.jpg",
     "loupe-win": "win/spatiloupe.jpg", "reel-play-win": "win/spatireel-playing.jpg", "reel-lib-win": "win/spatireel-library.jpg", "qc-win": "win/remote.jpg"}  # SpatiMesh is cropped to its window by hand: its picture carries the shadow round it
for k, v in W.items(): put(shots / (k + ".png"), v, 1440)
R = {"launcher-own": "room/launcher.jpg", "view-hud": "room/settings.jpg", "view-keyboard": "room/keyboard.jpg", "view-controller": "room/controller.jpg", "view-environment": "room/environment.jpg",
     "pal-room": "win/spatipal-room.jpg", "quill-room": "room/terminal.jpg", "reel-play": "room/film.jpg", "loupe-room": "room/picture.jpg", "shelf-room": "room/files.jpg", "figure": "room/pixel.jpg", "view-sidecar": "room/panel.jpg", "view-ai": "room/ai.jpg"}
for k, v in R.items(): put(shots / (k + ".png"), v, 1600, 84)
put(gen / "reef.png", "win/film.jpg", 1344, 88)
