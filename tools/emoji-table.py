#!/usr/bin/env python3
"""The on-screen keyboard's emoji, from Unicode's own list.

    tools/emoji-table.py emoji-test.txt > crates/spatiand-shell/src/emoji_table.rs

emoji-test.txt is https://unicode.org/Public/emoji/latest/emoji-test.txt: every emoji a keyboard
should offer, in the order and the groups keyboards show them in. Taken: the fully-qualified ones,
without the skin-tone forms (five more of each hand and person) and without the "Component" group,
which is the tones and hair themselves. Run again when Unicode adds to the list; which of them a
machine can draw is asked of its own emoji font when the keyboard opens.
"""
import sys

TONES = {0x1F3FB, 0x1F3FC, 0x1F3FD, 0x1F3FE, 0x1F3FF}
groups, version = [], "?"
for line in open(sys.argv[1], encoding="utf-8"):
    line = line.rstrip("\n")
    if line.startswith("# Version:"):
        version = line.split(":", 1)[1].strip()
    if line.startswith("# group:"):
        groups.append((line.split(":", 1)[1].strip(), []))
        continue
    if not line or line.startswith("#") or "; fully-qualified" not in line:
        continue
    points = [int(p, 16) for p in line.split(";")[0].split()]
    if TONES & set(points):
        continue
    groups[-1][1].append("".join(chr(p) for p in points))
groups = [g for g in groups if g[0] != "Component"]

print("//! The on-screen keyboard's emoji. Written by tools/emoji-table.py from Unicode's")
print(f"//! emoji-test.txt, version {version}: not edited by hand.")
print()
print("/// Each group's name and where its emoji begin and end in [`EMOJI`].")
print(f"pub const GROUPS: [(&str, usize, usize); {len(groups)}] = [")
at = 0
for name, emoji in groups:
    print(f'    ("{name}", {at}, {at + len(emoji)}),')
    at += len(emoji)
print("];")
print()
print("/// Every emoji offered, in Unicode's order.")
print(f"pub const EMOJI: [&str; {at}] = [")
for name, emoji in groups:
    print(f"    // {name}")
    for i in range(0, len(emoji), 12):
        print("    " + " ".join('"' + "".join(f"\\u{{{ord(c):X}}}" for c in e) + '",' for e in emoji[i:i + 12]))
print("];")
