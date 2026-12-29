#!/bin/sh
# tools/check-own-tls.sh <program or library>...
#
# One TLS and crypto library for every program of Spatiand's (the owner, 2026-12-29: "one source for
# all, fix one for all"): BoringSSL, the one file libspatiand_boringssl_<commit> that they share with FFmpeg
# (third_party/boringssl). Run by the scripts that make the packages, on every Rust program and FFmpeg
# library in one; it fails if any of them
#
#   - has a crypto library built in: aws-lc or ring, which a dependency's default feature brings in
#     without a word, or a BoringSSL of its own. `ldd` does not show one; what is left of it even in a
#     stripped program is the names of its source files;
#   - would load one of the system's, OpenSSL, GnuTLS or NSS;
#   - or if they do not all load the same one: a program built with another commit's BoringSSL.
#
# READELF names another readelf (the NDK's). On a Mac, for a Mac's programs, it is otool that is asked:
# **not run there yet** (2026-12-29).
set -u
bad=0
one=
readelf=${READELF:-readelf}
loads() { # what a program asks the loader for, a name a line
    if [ "$(uname -s)" = Darwin ] && [ -z "${READELF:-}" ]; then
        otool -L "$1" | sed -n 's|^[[:space:]]*\([^ ]*\) (compat.*|\1|p' | sed 's|.*/||' | grep -vxF "${1##*/}"
    else
        "$readelf" -dW "$1" | sed -n 's/.*(NEEDED).*\[\(.*\)\].*/\1/p'
    fi
}
[ $# -gt 0 ] || { echo "which programs?" >&2; exit 2; }
for program in "$@"; do
    case ${program##*/} in libspatiand_boringssl_*) continue ;; esac   # the one it is about
    [ -f "$program" ] || { echo "$program: no such program" >&2; bad=1; continue; }
    asked=$(loads "$program")
    # Without it nothing below could be told from a good program.
    [ -n "$asked" ] || { echo "$program: what it loads could not be read" >&2; bad=1; continue; }
    signs='aws-lc-sys-[0-9.]*/ /aws-lc/crypto/ /ring-0[0-9.]*/ crypto/fipsmodule/'
    # SpatiKey's own cryptography is aws-lc's still, in whatever has it in.
    case ${program##*/} in spatiand|Spatiand|spatikey|spatikey-host|libspatiand.so|libspatikey.so) signs='/ring-0[0-9.]*/' ;; esac
    for sign in $signs; do
        if grep -aqE "$sign" "$program"; then
            echo "$program has a crypto library built in ($sign)" >&2; bad=1
        fi
    done
    if echo "$asked" | grep -E '^lib(ssl|crypto|gnutls|nss3)\.' >&2; then
        echo "$program would load a TLS library of the system's" >&2; bad=1
    fi
    ours=$(echo "$asked" | grep '^libspatiand_boringssl')
    if [ -n "$ours" ] && [ -n "$one" ] && [ "$ours" != "$one" ]; then
        echo "$program loads $ours, and the ones before it $one" >&2; bad=1
    fi
    [ -z "$ours" ] || one=$ours
done
[ $bad = 0 ] && echo "no TLS library but the shared one${one:+ ($one)}"
exit $bad
