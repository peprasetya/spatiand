#!/bin/bash
# tools/tls-tsan.sh [<scratch folder>]
#
# The stream's packet keys (crates/spatiand-tls, src/packet.rs) say of themselves that several threads may
# use one at once: `unsafe impl Sync`. This runs the test of it with ThreadSanitizer watching both sides of
# it, the Rust and BoringSSL's C -- a BoringSSL built here for that, once as it is and once without its
# assembly, which the sanitizer cannot look into. Linux, with clang or GCC (CC, CXX); no nightly Rust: the sanitizer's own
# library comes with the ordinary one, and RUSTC_BOOTSTRAP lets it be asked for. After a change to
# packet.rs, and after a new BoringSSL (third_party/boringssl/take-rust.sh).
set -euo pipefail
repo=$(cd "$(dirname "$0")/.." && pwd)
work=${1:-$(python3 "$repo/tools/scratch_dir.py" tls-tsan)}
. "$repo/third_party/ffmpeg/versions.sh"
read -r commit _ < "$repo/third_party/boringssl/rust/COMMIT"
if command -v clang++ >/dev/null; then : "${CC:=clang}" "${CXX:=clang++}"; else : "${CC:=gcc}" "${CXX:=g++}"; fi
export CC CXX
flags="-fsanitize=thread -g -DBORINGSSL_SHARED_LIBRARY"
for asm in with without; do
    out=$work/$asm; rm -rf "$out"; mkdir -p "$out/lib"
    cmake -S "$BORINGSSL_SRC" -B "$work/build-$asm" -GNinja -DCMAKE_BUILD_TYPE=RelWithDebInfo -DBUILD_TESTING=OFF \
        -DCMAKE_POSITION_INDEPENDENT_CODE=ON -DBORINGSSL_PREFIX=spatiand -DCMAKE_C_FLAGS="$flags" -DCMAKE_CXX_FLAGS="$flags" \
        $([ $asm = with ] || echo -DOPENSSL_NO_ASM=1) > "$work/$asm.log"
    cmake --build "$work/build-$asm" --target ssl crypto >> "$work/$asm.log"
    # Not `-z defs`: the sanitizer's functions are in the program, once.
    "$CXX" -shared -o "$out/lib/libspatiand_boringssl.so" -Wl,-soname,libspatiand_boringssl.so \
        -Wl,--whole-archive "$work/build-$asm/libssl.a" "$work/build-$asm/libcrypto.a" -Wl,--no-whole-archive
    cp -R "$BORINGSSL_SRC/include" "$out/include"
    echo "boringssl $commit prefix spatiand linux" > "$out/.version"
    echo "== BoringSSL $asm its assembly"
    # The ordinary Rust's standard library is not built for the sanitizer, which takes what the test
    # harness sends from its one thread to another (`CompletedTest`) for a race: that alone is let pass.
    echo "race:test::event::CompletedTest" > "$work/harness"
    # --target, so that build scripts are built without it.
    (cd "$repo" && env -u LD_LIBRARY_PATH SPATIAND_BORINGSSL_OUT="$out" CARGO_TARGET_DIR="$work/target" RUSTC_BOOTSTRAP=1 \
        RUSTFLAGS="-Zsanitizer=thread -Cunsafe-allow-abi-mismatch=sanitizer" TSAN_OPTIONS="halt_on_error=1 suppressions=$work/harness" \
        cargo test --locked --target x86_64-unknown-linux-gnu -p spatiand-tls --lib -- --test-threads=1 one_key_serves_many_threads_at_once)
done
