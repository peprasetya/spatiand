#!/bin/sh
# Takes BoringSSL's own Rust crates into rust/ again, from the BoringSSL that Spatiand is built on: run
# once after SpatiMesh's Chromium, and BoringSSL with it, has moved (third_party/chromium/rebase); until
# then third_party/boringssl/build.sh refuses the new source, and says so.
#
#   third_party/boringssl/take-rust.sh [--build-script-read]
#
# Then: read `git diff third_party/boringssl/rust`, build (third_party/ffmpeg/build.sh <platform>, on
# every platform: a new file for all that load it) and run the tests of crates/spatiand-tls, which hold
# BoringSSL's provider and Spatiand's own additions to the RFCs, and tools/old-and-new.py.
#
# rust/README.md says what is taken and what is Spatiand's. What is Spatiand's -- bssl-sys's build.rs
# and Cargo.toml -- stands in place of files of BoringSSL's, so nothing can fail to apply; what can
# happen is that BoringSSL changes one of those and ours does not follow. So rust/OURS-FOR keeps the
# checksums of the files ours were written against, and when one has changed this stops, and shows it.
# Bring ours to it by hand, then run this with --build-script-read.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
. "$here/../ffmpeg/versions.sh"
rust=$here/rust
git -C "$BORINGSSL_SRC" rev-parse HEAD >/dev/null
[ -z "$(git -C "$BORINGSSL_SRC" status --porcelain --untracked-files=no)" ] ||
    { echo "the BoringSSL at $BORINGSSL_SRC has changes that are not committed" >&2; exit 1; }
now="$(git -C "$BORINGSSL_SRC" rev-parse HEAD) $(git -C "$BORINGSSL_SRC" rev-parse 'HEAD^{tree}')"
read -r was _ < "$rust/COMMIT"

replaced="rust/bssl-sys/build.rs rust/bssl-sys/Cargo.toml rust/bssl-sys/CMakeLists.txt"
sums() { for f in $replaced; do git -C "$BORINGSSL_SRC" rev-parse "HEAD:$f" | tr '\n' ' '; echo "$f"; done; }
if ! sums | cmp -s - "$rust/OURS-FOR" && [ "${1:-}" != --build-script-read ]; then
    sums | diff "$rust/OURS-FOR" - >&2 || true
    git -C "$BORINGSSL_SRC" diff "$was" HEAD -- $replaced >&2 ||
        echo "(the old commit, $was, is not in that checkout: https://boringssl.googlesource.com/boringssl has it)" >&2
    echo "BoringSSL has changed what these make in its place: rust/bssl-sys/build.rs and Cargo.toml (above). Bring them to it, then: $0 --build-script-read" >&2
    exit 1
fi

part=$(mktemp -d "$here/.taken.XXXXXX"); trap 'rm -rf "$part"' EXIT
git -C "$BORINGSSL_SRC" archive HEAD rust/bssl-sys rust/bssl-crypto rust/bssl-rustls-adapters | tar -x -C "$part"
# What only BoringSSL's own build and checks read.
rm -f "$part"/rust/*/deny.toml "$part/rust/bssl-sys/CMakeLists.txt"
cp "$rust/bssl-sys/build.rs" "$rust/bssl-sys/Cargo.toml" "$part/rust/bssl-sys/"
for crate in bssl-sys bssl-crypto bssl-rustls-adapters; do
    rm -rf "${rust:?}/$crate"
    mv "$part/rust/$crate" "$rust/$crate"
done
git -C "$BORINGSSL_SRC" show HEAD:LICENSE > "$here/LICENSE"
echo "$now" > "$rust/COMMIT"
sums > "$rust/OURS-FOR"
echo "BoringSSL's Rust crates are of ${now%% *} now (they were of $was)"
