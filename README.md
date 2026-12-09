# driftless

Add the dub from one release of a film to a better release of the same film: **in sync, without
re-encoding the video, verified automatically.**

```
driftless mux Movie.2160p.mkv Movie_DE.mp4
```

driftless measures how the donor's audio lines up with the target's, including frame-rate speed
differences (23.976 vs 24 vs 25 fps) and small edit differences between releases. It adds the donor
track to a copy of the target and then re-measures the result along the whole runtime. An output that
fails the check is not kept.

## How it works

1. **Probe** both files (ffprobe): frame rates, tracks, languages.
2. **Envelopes**: ffmpeg decodes one audio track of each to mono 8 kHz; driftless computes 1 ms log-energy
   envelopes of the 100 Hz to 3.8 kHz band. Dubs are mixed onto the same music and effects stem, so the
   envelopes match across languages.
3. **Coarse search** per speed candidate (from the fps pair plus the known conversions): 60 s windows
   searched over the whole target, so no manual pre-alignment is needed.
4. **Fine probes** every 10 s, robust fit, and segmentation into constant-offset runs where the
   releases differ by small edits.
5. **Render + mux**: when nothing must change the dub is copied untouched; otherwise it is stretched
   by an exact ratio, placed sample-exactly on the target timeline (splices in quiet spots) and
   encoded (FLAC by default), next to the stream-copied target streams.
6. **Verify**: re-measure the new track against the target's original audio. Pass, or delete.

Details: [docs/algorithm.md](docs/algorithm.md).

## Usage

```
driftless                                 # terminal UI: pick files, live offset plot, confirm, mux
driftless analyze TARGET DONOR            # read-only: candidates, offset curve, segments, plan
driftless analyze TARGET DONOR --json     # the same, machine-readable
driftless mux TARGET DONOR [-o OUT.mkv] [--lang de] [--codec auto] [--default] [--report report.json]
driftless verify OUT.mkv --target TARGET  # check any muxed file
```

All options: [docs/cli.md](docs/cli.md) or `driftless --help`.

## Requirements

- `ffmpeg` and `ffprobe` on `PATH` or next to the executable (`DRIFTLESS_FFMPEG` / `DRIFTLESS_FFPROBE`
  override). They run as subprocesses; nothing links against ffmpeg.
- Rust 1.85+ to build: `cargo build --release` → `target/release/driftless`.

Linux and Windows are both supported targets (CI tests on Linux and cross-builds the Windows `.exe`).

## Status

Phase 1 (core and CLI) and phase 2 (TUI) work on both test sets ([docs/testing.md](docs/testing.md)).
The best ideas of the tools surveyed before starting (dubmux, remuxy, EternalDub, avsync) are merged
in; the list is in [docs/roadmap.md](docs/roadmap.md). Next: frame-accurate edit handling and gap
filling, then a native Windows GUI.
