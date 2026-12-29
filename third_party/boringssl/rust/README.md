# BoringSSL's own Rust crates

`bssl-sys` (the C functions), `bssl-crypto` (keys, digests, ciphers in Rust's terms) and
`bssl-rustls-adapters` (the crypto provider for rustls), which BoringSSL keeps in its own tree under
`rust/`. They are here, and not a dependency of Cargo's, because nobody publishes them: the names on
crates.io are held by placeholders, and each of these is `publish = false`. When BoringSSL publishes
them, this folder goes.

**Where they are from.** The BoringSSL checkout that everything of Spatiand's is built on -- the one in the
tree of SpatiMesh's Chromium, `third_party/boringssl/src` (`../../ffmpeg/versions.sh`) -- at the
commit in `COMMIT`: the revision that Chromium pins with SpatiMesh's one patch on it
(`third_party/chromium/patches/sub/boringssl`, which touches none of this). Beside the commit stands
its tree, which is what a source is held to. Apache 2.0 (`../LICENSE`).

**What is as it was**: every file of `bssl-crypto` and `bssl-rustls-adapters`, and `bssl-sys`'s
`src/`, `wrapper.h` and `README.md`. Left out: `deny.toml` and `CMakeLists.txt`, which only BoringSSL's own
build reads. Do not change a file of these here: what BoringSSL's provider lacks is in
`crates/spatiand-tls`.

**What is Spatiand's**: `bssl-sys/build.rs`, and `bssl-sys/Cargo.toml` with what that script needs.
BoringSSL's own takes bindings that its CMake has made and links two archives into each program;
this one makes the bindings itself, with the same arguments to bindgen (from its `CMakeLists.txt`), from
the headers beside the one shared file, `libspatiand_boringssl_<commit>`, and links that. It refuses a
file of another commit than `COMMIT`. The crates' own tests are not run here; `crates/spatiand-tls`
has what holds them to the RFCs.

**A new commit** (SpatiMesh moved to a new Chromium): `../take-rust.sh`, then read its diff. It stops
if BoringSSL has changed a file that ours stands in place of (`OURS-FOR` has their checksums).
