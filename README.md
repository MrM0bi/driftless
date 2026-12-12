<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/icon/wordmark-dark.svg">
    <img src="assets/icon/wordmark-light.svg" width="300" alt="driftless">
  </picture>
</p>

<p align="center">
  <b>Add the dub from one release of a film to a better release of the same film:<br>
  in sync, without re-encoding the video, verified automatically.</b>
</p>

<p align="center">
  Windows and Linux · desktop GUI, terminal UI and CLI · GPL-3.0
</p>

![The driftless GUI after the analysis: a 25 fps release placed onto a 24 fps one, with the player at the cut it bridged](assets/screenshots/gui-analysis.png)

driftless measures how the donor's audio lines up with the target's, including frame-rate speed
differences (23.976 vs 24 vs 25 fps) and small edit differences between releases. It adds the donor
track to a copy of the target and then re-measures the result along the whole runtime. An output that
fails the check is not kept.

## What it does

- **Measures instead of trusting metadata.** Finds the offset on its own, with no manual
  pre-alignment, and decides the speed (exact ratios such as 24/25 or 1001/1000) from the audio, not
  from frame-rate flags that are sometimes wrong.
- **Handles edit differences and drift.** Splits the film into segments where the releases differ
  by cuts or added scenes, follows a dub that drifts slowly against the picture, places a cut scene
  by comparing the pictures, and fills stretches without dub with the original audio, level-matched.
  A sensitivity slider (from one offset to every change) and a few advanced settings decide how
  eagerly it splits.
- **Hears past different mixes.** Where the two mixes differ (a remix against an older stereo
  track), it also measures on left minus right, which cancels the dialogue and keeps the shared
  music and effects.
- **Never touches the video.** The picture and every kept track are stream-copied; the dub is copied
  untouched when nothing has to change, otherwise stretched by an exact ratio, placed sample-exactly
  and encoded (FLAC by default).
- **Proves the result.** Re-measures every added track against the target's original audio, checks
  track counts, tags, duration and interleaving, and deletes outputs that fail.
- **Several donors at once.** Pick audio and subtitle tracks from each; subtitles are retimed with the
  same map. Language, title, default track, codec and a per-segment nudge are yours to set.
- **Look and listen where it matters.** The built-in player shows the target picture with the planned
  dub, the original audio, or both alternating, starting at any spot the analysis flags.
- **Whole seasons.** Batch mode pairs a folder of episodes with a folder of dubs (also across naming
  schemes) and runs them as a queue, with a drift graph per pair.
- **Local and scriptable.** No network, no accounts. The CLI has JSON output and reports, and
  `driftless mcp` serves the same jobs to AI agents.

## Screenshots

| Output verified in the GUI | The same flow in the terminal |
|---|---|
| ![Output step: PASS, median 0.1 ms, tracks before and after, the drift measured after the mux](assets/screenshots/gui-verified.png) | ![Terminal UI after mux and verify: the PASS box, the timeline and the verified drift in braille](assets/screenshots/tui.png) |

<details>
<summary>Choosing tracks (GUI)</summary>

![Sources step: the target and a donor with their audio and subtitle tracks](assets/screenshots/gui-sources.png)

</details>

The screenshots show [Tears of Steel](https://mango.blender.org/) and a 25 fps copy made from it with
a different intro, one scene cut and the official music-and-effects mix as the "dub".

## Usage

**GUI (Windows, Linux):** start `driftless-gui.exe` / `driftless-gui` (or with `TARGET DONOR...`).
Three steps: drop the target and one or more donors and tick the tracks you want; *Analyze* and check
the listed spots in the built-in player; pick the output's default track and *Mux + verify*.

**Terminal and scripts:**

```
driftless                                 # terminal UI: the GUI's steps and timeline, keys and mouse
driftless TARGET DONOR [mux options]      # mux + verify in one go (same as `driftless mux`)
driftless analyze TARGET DONOR            # read-only: candidates, offset curve, segments, plan
driftless analyze TARGET DONOR --json     # the same, machine-readable
driftless mux TARGET DONOR [-o OUT.mkv] [--lang de] [--codec auto] [--default] [--report report.json]
driftless mux TARGET DONOR1 DONOR2 --add D1:a0 --add D2:s1 --keep-subs none   # several donors, chosen tracks
driftless batch SEASON_DIR DUB_DIR --dry-run                                   # pair S01E01... and mux each
driftless verify OUT.mkv --target TARGET  # check any muxed file
driftless doctor                          # what is installed, links for what is missing
driftless mcp                             # MCP server for AI agents (docs/agents.md)
```

All options: [docs/cli.md](docs/cli.md) or `driftless --help`.

## How it works

1. **Probe** both files (ffprobe): frame rates, tracks, languages.
2. **Envelopes**: ffmpeg decodes one audio track of each to mono 8 kHz; driftless computes 1 ms
   log-energy envelopes of the 100 Hz to 3.8 kHz band. Dubs are mixed onto the same music and effects
   stem, so the envelopes match across languages.
3. **Coarse search** per speed candidate (from the fps pair plus the known conversions): 60 s windows
   searched over the whole target, so no manual pre-alignment is needed.
4. **Fine probes** every 10 s, robust fit, and segmentation into constant-offset runs where the
   releases differ by small edits.
5. **Render + mux**: when nothing must change the dub is copied untouched; otherwise it is stretched
   by an exact ratio, placed sample-exactly on the target timeline (splices in quiet spots) and
   encoded, next to the stream-copied target streams.
6. **Verify**: re-measure the new track against the target's original audio. Pass, or delete.

Details: [docs/algorithm.md](docs/algorithm.md).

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

## Building

Rust 1.85+, `cargo build --release` → `target/release/driftless` and `driftless-gui` (on Linux the
GUI's audio output needs `libasound2-dev`). Windows executables from Linux:
`scripts/windows-build.sh` (cargo-zigbuild, no mingw needed). CI tests on Linux and type-checks the
Windows target.

## Status

Phases 1-6 are done: core and CLI, TUI, cut and added scenes with gap filling, the Windows GUI, and
several donors with track selection, retimed subtitles, mkvmerge, picture-placed cut scenes and batch
mode, and the redesigned GUI with a built-in player ([docs/testing.md](docs/testing.md) has the
results). Versions are `YYYY-MM.N` (from git); a tagged version becomes a GitHub release with the CLI
and the GUI for Windows (with ffmpeg) and Linux. The best ideas of the tools surveyed before starting
(dubmux, remuxy, EternalDub, avsync) are merged in; they and the open ideas are listed in
[docs/roadmap.md](docs/roadmap.md).

## License

driftless is free software under the [GNU General Public License, version 3](LICENSE) or later.
The Windows release includes FFmpeg (LGPL 3, unchanged builds from
[FFmpeg-Builds](https://github.com/FFmpeg-Builds/FFmpeg-Builds)); its license and source travel with
it (`ffmpeg/README.txt`, and the source archives attached to each release). The wordmark is set in
[Schibsted Grotesk](https://github.com/schibsted/schibsted-grotesk) (SIL Open Font License,
`assets/fonts/OFL.txt`).

Screenshots: *Tears of Steel* © Blender Foundation | [mango.blender.org](https://mango.blender.org/),
[CC BY 3.0](https://creativecommons.org/licenses/by/3.0/); soundtrack © Joram Letwory,
[CC BY-ND 3.0](https://creativecommons.org/licenses/by-nd/3.0/).
