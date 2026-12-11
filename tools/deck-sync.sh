#!/bin/sh
# Copies the repository's tracked files to the Deck's checkout (/home/deck/spatiand), which the
# Deck's session runs from. Never .cargo/: the Deck's .cargo/config.toml is the Deck's own build
# environment (FFmpeg, libva, the rpath; a copy at ~/spatiand-build/config.toml.deck), while the
# repository's is the Mac's. rsync's --exclude does not stop a path named in --files-from, so the
# list is filtered here (it was overwritten twice on 2026-11-14/15 that way).
set -e
cd "$(dirname "$0")/.."
git ls-files -z | tr '\0' '\n' | grep -v '^\.cargo/' | tr '\n' '\0' |
    rsync -az --from0 --files-from=- ./ deck@steamdeck:/home/deck/spatiand/
ssh deck@steamdeck 'cmp -s ~/spatiand/.cargo/config.toml ~/spatiand-build/config.toml.deck || { echo "the Deck build config differs from its copy" >&2; exit 1; }'
# The storage service is Go, and the Deck has no Go: built here, for the Deck, and sent beside the
# programs its build makes (target/release), where the applications look for it. The Deck's own
# build never made it, so it stayed as it was first copied (2026-10-20) through every change of
# the service until 2026-12-04. Sent only when it differs (-c): the same source builds the same
# bytes (-trimpath, and no git revision stamped in: Go stamps one by itself, and every commit of
# the repository then made a different program), and a new file's time would have the
# applications replace the running service for nothing.
GO=$(command -v go || { [ -x "$HOME/.local/go/bin/go" ] && echo "$HOME/.local/go/bin/go"; } || true)
if [ -n "$GO" ]; then
    built=$(mktemp -d "$(python3 tools/scratch_dir.py deck-sync)/storage-XXXXXX")
    PATH=$(dirname "$GO"):$PATH GOFLAGS=-buildvcs=false storage/build.sh linux "$built/spatiand-storage" >/dev/null
    rsync -c "$built/spatiand-storage" deck@steamdeck:/home/deck/spatiand/target/release/spatiand-storage
    rm -rf "$built"; rmdir "$(dirname "$built")" 2>/dev/null || true
    echo "the storage service built; sent if it differed"
else
    echo "warning: no Go here: the Deck's storage service was not built (storage/build.sh linux, then copy it to target/release/)" >&2
fi
echo "synced to the Deck"
