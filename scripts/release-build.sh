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
# unzip, zip.
set -eu
tag="${1:-}"
[ "$(git rev-parse --is-shallow-repository)" = false ] || { echo "shallow clone: the version needs the full history"; exit 1; }

# The Windows ffmpeg: BtbN's LGPL shared build from a month-end autobuild (those are kept). To
# update, pick a newer month-end autobuild of the same kind and replace all five values.
FF_AUTOBUILD=autobuild-2026-10-31-12-59
FF_VERSION=n8.1.3-27-g8dca1586f4
FF_COMMIT=8dca1586f468bfcbb78ae3ed618af1361d9f140a
FF_ZIP=ffmpeg-$FF_VERSION-win64-lgpl-shared-8.1
FF_SHA256=5cef7bc48e513f3cee7c881e8b2999d835541edb1846c3e89443a67f8f8556ab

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
