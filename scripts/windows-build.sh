#!/usr/bin/env sh
# Build the Windows executables (driftless.exe, driftless-gui.exe) from Linux or WSL without mingw:
# cargo-zigbuild links with zig against the UCRT, so the .exe files need only system DLLs.
# The .exe icon is compiled with `zig rc` (crates/*/build.rs).
# Needs: rustup target add x86_64-pc-windows-gnu; zig on PATH; cargo install --locked cargo-zigbuild.
#   DRIFTLESS_WIN_OUT  copy the .exe files here too (e.g. /mnt/c/Users/<you>/Tools)
set -eu
command -v zig >/dev/null || { echo "zig not on PATH (https://ziglang.org/download/)"; exit 1; }
command -v cargo-zigbuild >/dev/null || { echo "cargo install --locked cargo-zigbuild"; exit 1; }

target=x86_64-pc-windows-gnu
cargo zigbuild --locked --release --target "$target" -p driftless-cli -p driftless-gui
dir="${CARGO_TARGET_DIR:-target}/$target/release"
ls -l "$dir/driftless.exe" "$dir/driftless-gui.exe"
if [ -n "${DRIFTLESS_WIN_OUT:-}" ]; then
  cp "$dir/driftless.exe" "$dir/driftless-gui.exe" "$DRIFTLESS_WIN_OUT/"
  echo "copied to $DRIFTLESS_WIN_OUT"
fi
