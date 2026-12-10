#!/usr/bin/env sh
# Build the release archives for tag $1 (e.g. v0.2.0) into dist/:
#   driftless-<tag>-windows-x86_64.zip   driftless.exe, driftless-gui.exe (zig-linked, system DLLs only)
#   driftless-<tag>-linux-x86_64.tar.gz  driftless, driftless-gui
# Needs: rustup target x86_64-pc-windows-gnu, zig and cargo-zigbuild on PATH, zip.
set -eu
tag="${1:?usage: release-build.sh TAG}"
want="v$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n 1)"
[ "$tag" = "$want" ] || { echo "tag $tag does not match the workspace version $want"; exit 1; }

cargo build --locked --release -p driftless-cli -p driftless-gui
cargo zigbuild --locked --release --target x86_64-pc-windows-gnu -p driftless-cli -p driftless-gui

rm -rf dist && mkdir -p dist/win dist/linux
cp target/x86_64-pc-windows-gnu/release/driftless.exe target/x86_64-pc-windows-gnu/release/driftless-gui.exe dist/win/
cp target/release/driftless target/release/driftless-gui dist/linux/
for d in win linux; do cp README.md LICENSE* "dist/$d/" 2>/dev/null || cp README.md "dist/$d/"; done
(cd dist/win && zip -q -9 "../driftless-$tag-windows-x86_64.zip" ./*)
tar -C dist/linux -czf "dist/driftless-$tag-linux-x86_64.tar.gz" .
rm -rf dist/win dist/linux
ls -l dist
