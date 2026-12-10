<img src="assets/icon/driftless.svg" width="96" align="right" alt="">

# driftless

Add the dub from one release of a film to a better release of the same film: **in sync, without
re-encoding the video, verified automatically.**

```
driftless Movie.2160p.mkv Movie_DE.mp4      # = driftless mux ...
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

**GUI (Windows, Linux):** start `driftless-gui.exe` / `driftless-gui` (or with `TARGET DONOR...`). Three steps: drop
the target and one or more donors and tick the tracks you want; *Analyze* and check the listed spots
in the built-in player (target picture with the dub, the original audio, or both alternating); pick
the output's default track and *Mux + verify*.

```
driftless                                 # terminal UI: the GUI's steps and timeline, keys and mouse
driftless TARGET DONOR [mux options]      # mux + verify in one go (same as `driftless mux`)
driftless analyze TARGET DONOR            # read-only: candidates, offset curve, segments, plan
driftless analyze TARGET DONOR --json     # the same, machine-readable
driftless mux TARGET DONOR [-o OUT.mkv] [--lang de] [--codec auto] [--default] [--report report.json]
driftless mux TARGET DONOR1 DONOR2 --add D1:a0 --add D2:s1 --keep-subs none   # several donors, chosen tracks
driftless batch SEASON_DIR DUB_DIR --dry-run                                   # pair S01E01... and mux each
driftless verify OUT.mkv --target TARGET  # check any muxed file
driftless mcp                             # MCP server for AI agents (docs/agents.md)
```

All options: [docs/cli.md](docs/cli.md) or `driftless --help`.

## Requirements

- `ffmpeg` and `ffprobe` on `PATH` or next to the executable (`DRIFTLESS_FFMPEG` / `DRIFTLESS_FFPROBE`
  override). They run as subprocesses; nothing links against ffmpeg.
- Optional: `mkvmerge` (MKVToolNix) muxes Matroska targets when installed (PATH, next to the
  executable, MKVToolNix's default Windows folder, or `DRIFTLESS_MKVMERGE`).
- Rust 1.85+ to build: `cargo build --release` → `target/release/driftless` and `driftless-gui`
  (on Linux the GUI's audio output needs `libasound2-dev`).
  Windows executables from Linux: `scripts/windows-build.sh` (cargo-zigbuild, no mingw needed).

Linux and Windows are both supported targets (CI tests on Linux and type-checks the Windows target).
The GUI runs on Linux too (X11 or Wayland; file dialogs through the XDG desktop portal, paths can also
be typed or dropped; audio through ALSA, which PipeWire and PulseAudio provide). macOS is planned.

## Status

Phases 1-6 are done: core and CLI, TUI, cut and added scenes with gap filling, the Windows GUI, and
several donors with track selection, retimed subtitles, mkvmerge, picture-placed cut scenes and batch
mode, and the redesigned GUI with a built-in player ([docs/testing.md](docs/testing.md) has the results). Releases: tags `v*` build Windows and
Linux archives. The best ideas of the tools surveyed before
starting (dubmux, remuxy, EternalDub, avsync) are merged in; they and the open ideas are listed in
[docs/roadmap.md](docs/roadmap.md).
