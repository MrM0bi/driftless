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

`driftless doctor` checks all of this and prints where to get what is missing; the GUI and the TUI
show the same as notices when they start.

| What | Needed for | Windows release | Linux | Get it |
|------|------------|-----------------|-------|--------|
| `ffmpeg`, `ffprobe` | everything | **included** (`ffmpeg/` folder) | distribution package (`ffmpeg`) | [ffmpeg.org](https://ffmpeg.org/download.html) |
| `mkvmerge` (MKVToolNix) | optional: muxes Matroska targets (else ffmpeg does) | install MKVToolNix | `mkvtoolnix` package | [mkvtoolnix.download](https://mkvtoolnix.download/downloads.html) |
| ALSA (`libasound.so.2`) | GUI (player audio; PipeWire and PulseAudio provide it) | - | `libasound2` | distribution package |
| XDG desktop portal with a backend | GUI file dialogs (paths can also be typed or dropped) | - | `xdg-desktop-portal` + `-gtk`, `-kde` or `-gnome` | [xdg-desktop-portal](https://flatpak.github.io/xdg-desktop-portal/) |
| `xdg-open` | GUI and TUI "show in folder" | - | `xdg-utils` | [xdg-utils](https://www.freedesktop.org/wiki/Software/xdg-utils/) |

ffmpeg, ffprobe and mkvmerge run as subprocesses (nothing links against them). Lookup: the
`DRIFTLESS_FFMPEG` / `DRIFTLESS_FFPROBE` / `DRIFTLESS_MKVMERGE` variables, then next to the
executable or in its `ffmpeg` folder, then PATH (mkvmerge also in MKVToolNix's Windows folder). The
GUI needs OpenGL and X11 or Wayland on Linux; on Windows it needs only system DLLs. macOS is planned.

Building: Rust 1.85+, `cargo build --release` → `target/release/driftless` and `driftless-gui` (on
Linux the GUI's audio output needs `libasound2-dev`). Windows executables from Linux:
`scripts/windows-build.sh` (cargo-zigbuild, no mingw needed). CI tests on Linux and type-checks the
Windows target.

## Status

Phases 1-6 are done: core and CLI, TUI, cut and added scenes with gap filling, the Windows GUI, and
several donors with track selection, retimed subtitles, mkvmerge, picture-placed cut scenes and batch
mode, and the redesigned GUI with a built-in player ([docs/testing.md](docs/testing.md) has the results). Versions are `YYYY-MM.N` (from git); a tagged version
becomes a GitHub release with the CLI and the GUI for Windows (with ffmpeg) and Linux. The best ideas of the tools surveyed before
starting (dubmux, remuxy, EternalDub, avsync) are merged in; they and the open ideas are listed in
[docs/roadmap.md](docs/roadmap.md).

## License

driftless is free software under the [GNU General Public License, version 3](LICENSE) or later.
The Windows release includes FFmpeg (LGPL 3, unchanged builds from
[FFmpeg-Builds](https://github.com/FFmpeg-Builds/FFmpeg-Builds)); its license and source travel with
it (`ffmpeg/README.txt`, and the source archives attached to each release).
