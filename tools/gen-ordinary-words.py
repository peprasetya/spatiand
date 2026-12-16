#!/usr/bin/env python3
"""The ordinary English words dictation's glossary tells coined names from, as a Bloom filter:
crates/spatiand-voice/data/ordinary-en.bloom (read by crates/spatiand-voice/src/ordinary.rs,
whose hash this must match).

From SCOWL's American English list as Debian packages it (wamerican,
/usr/share/dict/american-english; its notice is in third_party/NOTICES.md): every entry of
letters only, lower-cased, names of people and places included -- "Linus" is not a coined word
either. 2^20 bits and 7 hashes: about one coined word in 300 is taken for an ordinary one.

    python3 tools/gen-ordinary-words.py [word list]
"""
import pathlib
import sys

BITS = 1 << 20
HASHES = 7


def fnv(word: bytes) -> int:
    h = 0xCBF29CE484222325
    for b in word:
        h ^= b
        h = (h * 0x100000001B3) & 0xFFFFFFFFFFFFFFFF
    return h


def main() -> None:
    source = sys.argv[1] if len(sys.argv) > 1 else "/usr/share/dict/american-english"
    words = set()
    for line in open(source, encoding="utf-8"):
        w = line.strip()
        if len(w) >= 2 and w.isascii() and w.isalpha():
            words.add(w.lower())
    bits = bytearray(BITS // 8)
    for w in words:
        h = fnv(w.encode())
        a, b = h & 0xFFFFFFFF, (h >> 32) | 1
        for i in range(HASHES):
            at = (a + i * b) % BITS
            bits[at // 8] |= 1 << (at % 8)
    out = pathlib.Path(__file__).resolve().parent.parent / "crates/spatiand-voice/data/ordinary-en.bloom"
    out.write_bytes(bits)
    print(f"{len(words)} words -> {out} ({len(bits)} bytes)")


if __name__ == "__main__":
    main()
