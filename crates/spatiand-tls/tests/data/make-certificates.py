#!/usr/bin/env python3
"""The certificates `tests/certificates.rs` reads: for each way of signing one, an authority of its
own and what it signed for "made-up.example", by OpenSSL -- another library than the one that is to
check them. Run once (2026-12-29); run again it writes others, as good. The keys are kept nowhere.

    python3 -I make-certificates.py <folder for the .der files>
"""
import os, subprocess, sys, tempfile

out = os.path.abspath(sys.argv[1])
os.chdir(tempfile.mkdtemp())
open("ca.cnf", "w").write("[req]\ndistinguished_name=name\nx509_extensions=ca\n[name]\n[ca]\nbasicConstraints=critical,CA:TRUE\nkeyUsage=critical,keyCertSign\n")
open("leaf.cnf", "w").write("basicConstraints=critical,CA:FALSE\nsubjectAltName=DNS:made-up.example\nextendedKeyUsage=serverAuth\n")


def openssl(*args, data=None):
    return subprocess.run(["openssl", *args], check=True, input=data, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL).stdout


def length(n):
    if n < 128:
        return bytes([n])
    b = n.to_bytes((n.bit_length() + 7) // 8, "big")
    return bytes([0x80 | len(b)]) + b


def parts(der):
    """What a DER sequence holds, each part whole."""
    def one(at):
        n, head = der[at + 1], 2
        if n & 0x80:
            head += n & 0x7F
            n = int.from_bytes(der[at + 2:at + head], "big")
        return at + head, at + head + n
    at, end = one(0)
    found = []
    while at < end:
        _, after = one(at)
        found.append(der[at:after])
        at = after
    return found


def sequence(items):
    body = b"".join(items)
    return b"\x30" + length(len(body)) + body


def without_parameters(der, key, digest):
    """The same certificate with sha...WithRSAEncryption's NULL left out, inside and outside, signed anew."""
    to_sign, algorithm, _ = parts(der)
    bare = sequence(parts(algorithm)[:1])
    items = parts(to_sign)
    assert items[2] == algorithm
    items[2] = bare
    to_sign = sequence(items)
    signature = openssl("dgst", f"-{digest}", "-sign", key, data=to_sign)
    return sequence([to_sign, bare, b"\x03" + length(len(signature) + 1) + b"\0" + signature])


def make(name, key, digest, *how, bare=False):
    openssl("genpkey", *key, "-out", "ca.key")
    how = [f"-{digest}", *how] if digest else how
    openssl("req", "-x509", "-new", "-key", "ca.key", *how, "-days", "36500", "-subj", f"/CN=made-up authority {name}",
            "-config", "ca.cnf", "-out", "ca.pem")
    openssl("genpkey", "-algorithm", "EC", "-pkeyopt", "ec_paramgen_curve:P-256", "-out", "leaf.key")
    openssl("req", "-new", "-key", "leaf.key", "-subj", "/CN=made-up.example", "-config", "ca.cnf", "-out", "leaf.csr")
    openssl("x509", "-req", "-in", "leaf.csr", "-CA", "ca.pem", "-CAkey", "ca.key", *how, "-days", "36500",
            "-extfile", "leaf.cnf", "-out", "leaf.pem")
    leaf = openssl("x509", "-in", "leaf.pem", "-outform", "DER")
    if bare:
        leaf = without_parameters(leaf, "ca.key", digest)
    open(f"{out}/{name}.ca.der", "wb").write(openssl("x509", "-in", "ca.pem", "-outform", "DER"))
    open(f"{out}/{name}.leaf.der", "wb").write(leaf)


def curve(name):
    return ["-algorithm", "EC", "-pkeyopt", f"ec_paramgen_curve:{name}"]


def rsa(bits):
    return ["-algorithm", "RSA", "-pkeyopt", f"rsa_keygen_bits:{bits}"]


for c in (256, 384, 521):
    for d in (256, 384, 512):
        make(f"p{c}-sha{d}", curve(f"P-{c}"), f"sha{d}")
for d in (256, 384, 512):
    make(f"rsa-sha{d}", rsa(2048), f"sha{d}")
    make(f"rsa-sha{d}-absent", rsa(2048), f"sha{d}", bare=True)
    make(f"rsa-pss-sha{d}", rsa(2048), f"sha{d}", "-sigopt", "rsa_padding_mode:pss", "-sigopt", "rsa_pss_saltlen:digest")
make("ed25519", ["-algorithm", "ED25519"], None)
# Not taken: too short a key.
make("rsa1024-sha256", rsa(1024), "sha256")
