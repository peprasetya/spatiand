#!/bin/sh
# tools/check-carried-libraries.sh <package folder> [library loaded by a name no file has whole]...
#
# The owner's rule (2026-11-26): one copy of every library that the browser, the applications and
# the room can share. Run by the scripts that make the packages, on the package as it will be
# shipped; it fails where
#
#   - SpatiMesh does not name FFmpeg's libavcodec: it has Chromium's own FFmpeg built in, as the
#     Mac's had from 2026-12-17 to 12-28 while Spatiand's lay beside it unused (mac/make-app.sh
#     makes the same check there);
#   - SpatiMesh does not allow the decoders of Spatiand-sound that this libavcodec gives for Dolby
#     Digital Plus, TrueHD and DTS (its patch 0086, Chromium's list of decoders): a page's film with
#     one of the three would be silent. The two go to a device together (mac/make-app.sh, the same);
#   - a library is there as two files (links to one file are the way to have it in two places);
#   - a library is there that no other file of the package names, neither as one it needs nor as
#     one it opens by name. What is loaded by a name that no file has whole is said by the caller:
#     what Java loads without lib and .so, and a name a program makes at run time (Chromium's
#     libqt%d_shim.so).
#
# It cannot see a library built into a program. READELF names another readelf (the NDK's, on a Mac).
set -eu
export LC_ALL=C   # one order for sort, uniq and comm
package=${1:?which package folder?}; shift
readelf=${READELF:-readelf}
# Said at once where there is none: without it nothing below could be told from a good package.
"$readelf" --version >/dev/null || { echo "no readelf ($readelf): set READELF" >&2; exit 1; }
work=$(mktemp -d); trap 'rm -rf "$work"' EXIT
bad=0

find "$package" -type f \( -name '*.so' -o -name '*.so.*' -o -perm -100 \) | sort > "$work/files"
: > "$work/libraries"; : > "$work/named"
while read -r file; do
    # A program carried under a library's name, as an APK must, is started and not loaded.
    case ${file##*/} in *.so|*.so.*) ;; *) continue ;; esac
    "$readelf" -lW "$file" 2>/dev/null | grep -q ' INTERP ' || echo "$file" >> "$work/libraries"
done < "$work/files"
[ -s "$work/libraries" ] || { echo "no libraries in $package" >&2; exit 1; }
sed 's|.*/||' "$work/libraries" | sort > "$work/names"

# By what a library is, whatever version its file is named for.
for twice in $(sed 's/\.so.*/.so/' "$work/names" | uniq -d); do
    echo "$twice is carried more than once:" >&2
    grep "/$twice" "$work/libraries" | sed 's/^/    /' >&2
    bad=1
done

while read -r file; do
    grep -aoF -f "$work/names" "$file" | sort -u | grep -vxF "${file##*/}" >> "$work/named" || true
    case ${file##*/} in spatimesh|libspatimesh_chromium.so)
        "$readelf" -dW "$file" | grep -q 'NEEDED.*\[libavcodec\.so' || {
            echo "$file does not load Spatiand's FFmpeg: Chromium's own is built into it (third_party/chromium/build.sh makes the exchange)" >&2
            bad=1
        }
        avcodec=$(grep -E '/libavcodec\.so[^/]*$' "$work/libraries" | head -1)
        if [ -n "$avcodec" ] && grep -aq spatiand_eac3 "$avcodec" && ! grep -aq spatiand_eac3 "$file"; then
            echo "$file is from before patch 0086: it does not allow the decoders this FFmpeg has for Dolby Digital Plus, TrueHD and DTS, and would play them silent" >&2
            bad=1
        fi ;;
    esac
done < "$work/files"
for java in "$@"; do echo "$java" >> "$work/named"; done
sort -u "$work/named" -o "$work/named"
for name in $(sort -u "$work/names" | comm -23 - "$work/named"); do
    echo "$name is carried and nothing in the package loads it" >&2
    bad=1
done
[ $bad = 0 ] && echo "each library carried once, and loaded by something ($(wc -l < "$work/names" | tr -d ' ') libraries)"
exit $bad
