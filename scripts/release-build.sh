#!/usr/bin/env sh
# Build the CLI and the GUI for Linux and Windows into dist/, named by the version (YYYY-MM.N from
# git, crates/driftless-core/build.rs):
#   driftless-<version>-windows-x86_64.zip   driftless.exe, driftless-gui.exe (zig-linked, system DLLs
#                                            only) and ffmpeg/ (ffmpeg.exe, ffprobe.exe, DLLs; LGPL)
#   driftless-<version>-linux-x86_64.tar.gz  driftless, driftless-gui (ffmpeg from the distribution)
# With a tag ($1, e.g. v2026-12.4; must be v<version> of the checked-out commit) also, for the release:
#   ffmpeg-<ffmpeg version>-source.tar.gz    the bundled ffmpeg's source and the scripts it was built
#   ffmpeg-builds-<autobuild>.tar.gz         with (LGPL: the source goes where the binaries go)
# Needs: full git history, rustup target x86_64-pc-windows-gnu, zig and cargo-zigbuild on PATH, curl,
# jq, unzip, zip.
set -eu
tag="${1:-}"
[ "$(git rev-parse --is-shallow-repository)" = false ] || { echo "shallow clone: the version needs the full history"; exit 1; }

# The Windows ffmpeg: the newest release line (nX.Y, not master) of FFmpeg-Builds' LGPL shared
# Windows build, from the newest month-end autobuild (FFmpeg-Builds deletes the daily ones; the
# month-end ones stay, so the links in the zip keep working). The download is checked against the
# SHA-256 GitHub publishes for it. FF_AUTOBUILD=autobuild-... pins another autobuild.
api=https://api.github.com/repos/FFmpeg-Builds/FFmpeg-Builds/releases
releases=$(curl -fsSL "$api?per_page=100")
if [ -z "${FF_AUTOBUILD:-}" ]; then
  # Months before the current one; the last autobuild of each is its month-end build.
  month=$(date -u +%Y-%m)
  FF_AUTOBUILD=$(printf '%s' "$releases" | jq -r --arg m "$month" '
    [.[].tag_name | select(startswith("autobuild-")) | select(.[10:17] < $m)]
    | group_by(.[10:17]) | map(max) | max // empty')
fi
[ -n "$FF_AUTOBUILD" ] || { echo "no month-end ffmpeg autobuild found"; exit 1; }
# The newest release line's asset: ffmpeg-n<version>-win64-lgpl-shared-<X.Y>.zip.
asset=$(printf '%s' "$releases" | jq -c --arg t "$FF_AUTOBUILD" '
  [.[] | select(.tag_name == $t) | .assets[] | select(.name | test("^ffmpeg-n.*-win64-lgpl-shared-[0-9.]+\\.zip$"))]
  | max_by(.name | capture("-(?<v>[0-9.]+)\\.zip$").v | split(".") | map(tonumber)) // empty')
[ -n "$asset" ] || { echo "$FF_AUTOBUILD has no release-line LGPL shared Windows build"; exit 1; }
FF_ZIP=$(printf '%s' "$asset" | jq -r '.name | rtrimstr(".zip")')
FF_SHA256=$(printf '%s' "$asset" | jq -r '.digest // "" | ltrimstr("sha256:")')
[ -n "$FF_SHA256" ] || { echo "GitHub lists no SHA-256 for $FF_ZIP"; exit 1; }
# ffmpeg-n9.1-7-gb19b76de55-win64-lgpl-shared-9.1 -> version n9.1-7-gb19b76de55, commit b19b76de55
FF_VERSION=$(printf '%s' "$FF_ZIP" | sed 's/^ffmpeg-//; s/-win64-lgpl-shared-.*//')
short=$(printf '%s' "$FF_VERSION" | sed 's/.*-g//')
FF_COMMIT=$(curl -fsSL "https://api.github.com/repos/FFmpeg/FFmpeg/commits/$short" | jq -r .sha)
echo "bundling ffmpeg $FF_VERSION ($FF_AUTOBUILD, commit $FF_COMMIT)"

cargo build --locked --release -p driftless-cli -p driftless-gui
cargo zigbuild --locked --release --target x86_64-pc-windows-gnu -p driftless-cli -p driftless-gui
version=$(target/release/driftless --version | cut -d' ' -f2)
[ -z "$tag" ] || [ "$tag" = "v$version" ] || { echo "tag $tag does not match this commit's version v$version"; exit 1; }

rm -rf dist && mkdir -p dist/win/ffmpeg dist/linux dist/ff
cp target/x86_64-pc-windows-gnu/release/driftless.exe target/x86_64-pc-windows-gnu/release/driftless-gui.exe dist/win/
cp target/release/driftless target/release/driftless-gui dist/linux/
for d in win linux; do cp README.md LICENSE "dist/$d/"; done

curl -fsSL -o dist/ff/ff.zip \
  "https://github.com/FFmpeg-Builds/FFmpeg-Builds/releases/download/$FF_AUTOBUILD/$FF_ZIP.zip"
echo "$FF_SHA256  dist/ff/ff.zip" | sha256sum -c -
unzip -q dist/ff/ff.zip -d dist/ff
cp "dist/ff/$FF_ZIP/bin/ffmpeg.exe" "dist/ff/$FF_ZIP/bin/ffprobe.exe" "dist/ff/$FF_ZIP"/bin/*.dll dist/win/ffmpeg/
cp "dist/ff/$FF_ZIP/LICENSE.txt" dist/win/ffmpeg/LICENSE.txt
cat > dist/win/ffmpeg/README.txt <<EOF
ffmpeg and ffprobe for driftless, unchanged from the FFmpeg-Builds project:
  $FF_ZIP.zip
  https://github.com/FFmpeg-Builds/FFmpeg-Builds/releases/tag/$FF_AUTOBUILD

FFmpeg is free software under the GNU Lesser General Public License, version 3 (LICENSE.txt);
it is not part of driftless, which runs it as a separate program. Its source (FFmpeg commit
$FF_COMMIT) and the build scripts are attached to the driftless release this archive comes from:
  ffmpeg-$FF_VERSION-source.tar.gz
  ffmpeg-builds-$FF_AUTOBUILD.tar.gz
and are also at https://github.com/FFmpeg/FFmpeg/tree/$FF_COMMIT.

To use another ffmpeg, replace these files or delete this folder (driftless then looks on PATH).
EOF
if [ -n "$tag" ]; then
  curl -fsSL -o "dist/ffmpeg-$FF_VERSION-source.tar.gz" "https://github.com/FFmpeg/FFmpeg/archive/$FF_COMMIT.tar.gz"
  curl -fsSL -o "dist/ffmpeg-builds-$FF_AUTOBUILD.tar.gz" \
    "https://github.com/FFmpeg-Builds/FFmpeg-Builds/archive/refs/tags/$FF_AUTOBUILD.tar.gz"
fi
rm -rf dist/ff

(cd dist/win && zip -q -9 -r "../driftless-$version-windows-x86_64.zip" .)
tar -C dist/linux -czf "dist/driftless-$version-linux-x86_64.tar.gz" .
rm -rf dist/win dist/linux
ls -l dist
