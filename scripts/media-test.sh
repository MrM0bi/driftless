#!/usr/bin/env sh
# Full end-to-end run against the local test sets: analyze regression tests, then mux + verify
# both sets into a scratch directory. Skips sets whose files are missing.
#   DRIFTLESS_MEDIA  media directory (default /mnt/s/Temp)
#   DRIFTLESS_OUT    output directory (default: a temp dir; outputs are large, 8-16 GB each)
set -eu
MEDIA="${DRIFTLESS_MEDIA:-/mnt/s/Temp}"
OUT="${DRIFTLESS_OUT:-$(mktemp -d)}"
export DRIFTLESS_MEDIA="$MEDIA"

cargo build --release -p driftless-cli
cargo test --release -p driftless-cli --test media -- --ignored

run() {
  target="$MEDIA/$1"; donor="$MEDIA/$2"; name="$3"
  if [ ! -f "$target" ] || [ ! -f "$donor" ]; then echo "skip $name (media missing)"; return 0; fi
  echo "== $name"
  ./target/release/driftless mux "$target" "$donor" -o "$OUT/$name.mkv" --force --report "$OUT/$name.json"
}
run "Southpaw_EN.mp4" "Southpaw_DE.mp4" southpaw
run "The Wild Robot_(2024)_WEBDL-2160p.mkv" "The Wild Robot_DE.mp4" wild-robot
echo "outputs and reports in $OUT (delete when done)"
