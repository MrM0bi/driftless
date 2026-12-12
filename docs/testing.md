# Testing

## Unit tests

`cargo test`: synthetic signals only (correlation, warping, fitting, segmentation, routing, filter
strings, language codes, ffprobe parsing), the shared session (file roles, guards, nudges), TUI
rendering, keys and clicks on ratatui's `TestBackend`, and GUI state on a headless egui context. No
media, no ffmpeg needed.

The real TUI can be driven in tmux (`tmux new -d -x 150 -y 46 driftless tui …`, `send-keys`, and
SGR mouse sequences via `send-keys -l`), its screen read with `capture-pane -p` (`-e` for colours).

## Real-media regression

Media lives outside the repo (default `/mnt/s/Temp`, override with `DRIFTLESS_MEDIA`). **Never copy
it into the repo.**

```bash
cargo test -p driftless-cli --test media -- --ignored   # analyze assertions, skips missing files
scripts/media-test.sh                                    # + full mux and verify of both sets
```

### Set 1: Southpaw (ground truth known)

| File | Role | Facts |
|------|------|-------|
| `Southpaw_EN.mp4` | target | HEVC 24 fps, E-AC3 7.1 eng, 7437.06 s |
| `Southpaw_DE.mp4` | donor | H.264 23.976 fps, AAC 2.0 44.1 kHz `und`, 7455.56 s |
| `Southpwd_EN.DE.mkv` | reference | dubmux output (speed 1.001, constant 10.977 s) |

Expected: speed **1001/1000** (frame-rate conversion), offset ≈ **10.97 s** at the start, and edit
steps. Measured (Dec 2026):

| Target time | Offset |
|-------------|--------|
| 0:00 - 0:49 | +10.971 s |
| 0:49 - 1:25 | +11.061 s |
| 1:25 - 1:38 | +11.007 s |
| 1:38 - 1:40 | +10.935 s |
| 1:40 - 1:45 | +11.007 s |
| 1:45 - 1:59:43 | +11.031 s |
| 1:59:50 - end (credits) | +17.833 s |

The first 11 s (logos before the German release starts) and the 6.8 s before the credits (content
the German release lacks) are gaps filled with the original audio. Until phase 3 the credits were
measured at +11.440 s from four probes locked onto repetitive music; the wide search found the real
offset (r ≈ 0.93 throughout the credits) and pruning removed the false level.

Segmented residual: median 0.4 ms, p95 5 ms (the same with the penalised partition, Dec 2026: the
same 7 segments, offsets within 1.5 ms). A single offset leaves 57 % of probes outside 30 ms.

End to end (`mux`, then verification): **PASS**, 100 % of 386 confident probes within 40 ms,
median 0.4 ms, p95 5.0 ms, max 11.2 ms.

`driftless verify Southpwd_EN.DE.mkv --target Southpaw_EN.mp4` (dubmux, constant offset): **FAIL**,
55 % within 40 ms, median 24 ms, p95 80 ms; the worst probes sit at +80-93 ms between 0:54 and 1:20,
the edit step a single offset cannot follow.

`--codec aac --default`: **PASS**, median 0.3 ms, p95 5.0 ms (before the encoder-priming fix the
median was a constant 21 ms, which verification rejected); the new track is the only default.
`--codec aac` muxed on Linux (ffmpeg 8.0) and on Windows (ffmpeg 9.1, mkvmerge): both **PASS**,
median 0.3 ms, and each file verifies the same with the other ffmpeg (Dec 2026; with the old early
start, ffmpeg 9.1 measured a constant 21.3 ms and failed).

An audio-only donor (`Southpaw_DE.m4a`, the DE track stream-copied out of the MP4) gives the same
speed, segments and residuals; the language is still guessed from the file name.

### Synthetic edits (ground truth exact)

`synthetic_cut_and_insert_are_found` builds a donor from `Southpaw_DE.mp4` with 20 s removed at
donor 30:00 and 15 s of pink noise inserted at donor 66:40, then analyzes it:

- forward jump +19.972 s (20 s / 1.001); the cut lies in a dialogue scene where neither offset
  correlates, so it can only be placed to ±14 s: the gap covers 29:43-30:31 (true 30:09-30:29) and a
  warning names it;
- backward step at 4007.05 s (expected 4007.06 s);
- end to end: **PASS**, median 0.2 ms, p95 4.6 ms; inside the gap the new track matches the original
  at r = 1.00.

### Set 2: The Wild Robot (reverse direction)

| File | Role | Facts |
|------|------|-------|
| `The Wild Robot_(2024)_WEBDL-2160p.mkv` | target | HEVC 23.976 fps, E-AC3 5.1 eng, 6106.72 s, no subtitles |
| `The Wild Robot_DE.mp4` | donor | H.264 **24 fps**, AAC 2.0, 6101.17 s |

The frame rates suggest slowing the donor by 1000/1001, but **the audio runs at the target's speed**:
speed 1 wins the coarse search 21/24 vs 1/24, and a constant offset of **-0.025 s** fits the whole
runtime (p95 residual 0.6 ms). The donor's video was re-timed to 24 fps without touching its audio.
The donor ends 5.6 s before the target; that tail is filled with the original audio.

End to end: **PASS**, 99 % of 394 confident probes within 40 ms, median 0.2 ms, p95 0.4 ms (three
low-correlation outlier probes, worst 273 ms at r 0.30).

`--nudge-ms 40` makes the offset +15 ms, so `auto` stream-copies the AAC: **PASS** against the
expected 40 ms (median 0.7 ms), and `--integrity` finds the video and original audio bit-identical.

### Set 3: LOTR Fellowship and The Two Towers (different mixes; not in the regression tests)

`LOTR/` in the media folder, not in the regression tests (a 27 GB target):

| File | Role | Facts |
|------|------|-------|
| `The Lord of the Rings- The Fellowship of the Ring_(2001)_Bluray-2160p.mkv` | target | HEVC 23.976 fps, AAC 7.1 eng (new remix), 17 DVD subtitle tracks, 13698.37 s |
| `Der Herr der Ringe - Die Gefährten Extended - Moflix-Stream.mp4` | donor | H.264 23.976 fps, AAC 2.0 `und` (older mix), 13699.24 s |

Speed 1, offset ≈ **-0.683 s**. The mixes differ, so the mix envelope places only 229 of 1369 probes
(median r 0.12, 164 of them in the end credits); the side fallback brings it to 432 (Dec 2026). The
dub drifts reel by reel (a sawtooth of 60-90 ms over 15-20 min, then a jump back): the old level rule
made 38 segments (15 of them on two probes), the penalised partition makes 20, two drifting
(-82, -45 ppm); a single offset is off by up to ~100 ms in places.

End to end with `--linear` (ffmpeg muxer): **FAIL**, 62 % of 439 confident probes within 40 ms,
median 15 ms, p95 102 ms. Before the side envelope the same mux was *not measurable* (225 of 1369
confident) and failed for that. With the old 38 segments: sync **ok**, 98 % of 436 confident
probes within 40 ms, median 3.0 ms, p95 15 ms. With the 16 segments (drift rendered, `--codec aac`):
sync **ok**, 95 % of 434 within 40 ms, median 3.9 ms. Both ffmpeg muxes failed interleaving (added audio
7.06 s from its video), with 17 sparse subtitle tracks in the file: an open ffmpeg-muxer issue.

The Two Towers (Extended, same kind of pair, 14132 s): 213 of 1412 probes confident (15 %), but in
every 10-minute stretch; 10 segments. In the end credits the German track steps +180 ms at about
3:44 with only three probes after it; a drift from four probes bridged it until drifts needed 12
probes spread over the segment, and the boundary sat 350 s early until every confident probe
narrowed it. End to end (`--codec aac`, ffmpeg muxer): **PASS**, 99 % of 211 within 40 ms, median
4.5 ms, p95 20.6 ms, interleaving 0.27 s. Before the coverage rule it was *unverified* (15 % < 25 %),
and the bridged credits measured -96...-219 ms after the mux.

## Windows and the GUI

The Windows executables are cross-built from WSL with `scripts/windows-build.sh` (zig, no mingw) and
run on the Windows side; ffmpeg 9.1 from winget is on the Windows PATH. The GUI has an unattended
smoke mode (`openspec/specs/gui/spec.md`), driven from WSL through `cmd.exe`:

```bash
cmd.exe /c smoke.bat   # sets DRIFTLESS_GUI_SMOKE=C:\Temp\smoke, optional _PLAY=1 and _OUT=S:\Temp\test.mkv,
                       # then runs driftless-gui.exe TARGET DONOR... (a .bat keeps paths with spaces intact)
# C:\Temp\smoke: sources.bmp, analyzed.bmp, playing.bmp, output.bmp, muxed.bmp, log.txt
```

The Linux GUI runs the same smoke mode on WSLg (`DISPLAY=:0`, screenshots at the default 1440×900,
where the player bar is narrowest): 2026-12-10, Southpaw, analysis and playback from the cut scene
with the picture within 25 ms of the clock (position 7175.38 s, frame 7175.37 s). WSL has no ALSA
route to its PulseAudio server, so the player runs on its silent clock there.

Results (2026-12-09, Windows 11):

- **Southpaw, CLI** (`driftless.exe mux`): same analysis as on Linux (speed 1001/1000, seven
  segments, credits +17.833 s); three ffmpeg processes and the router through Windows pipes:
  **PASS**, 100 % within 40 ms, median 0.3 ms, p95 5.0 ms.
- **Southpaw, GUI (redesign, 2026-12-10)**: target + `Southpaw_DE.mp4` + `sp-donor-subs.mkv` from
  the command line, smoke with `_PLAY` and `_OUT`: both donors analyzed; the spot list leads with
  the ±7 s cut scene; playback from it keeps the picture within 25 ms of the audio clock
  (position 7185.98 s, frame 7185.98 s); the mux of both added tracks **PASS**, median 0.3 ms each,
  interleaving 0.29 s.
- **The Wild Robot, GUI** (smoke with `_OUT`): analysis, mux and verification in the GUI: **PASS**,
  99 % within 40 ms, median 0.2 ms, p95 0.4 ms (same as the Linux CLI); verify points plotted live.
- **Batch mode, GUI (2026-12-10)**: smoke with `_BATCH=1` on hardlinked folders (targets:
  Southpaw_EN.mp4, The Wild Robot 2160p, TESTING.mkv and two earlier `.ger.mkv` outputs; donors:
  both DE files; output folder holding an empty `The Wild Robot_(2024)_WEBDL-2160p.ger.mkv`): the
  earlier outputs left out, two pairs by title and TESTING.mkv unpaired; Southpaw **PASS**, median
  0.3 ms (as a single mux), its drift graph showing the edit steps flattened to 0; The Wild Robot
  skipped, output exists.

## Several donors, subtitles, muxers, picture-placed cuts (phase 5)

Extra test files (outside the repo, rebuilt from the sets with ffmpeg; recipes in
`crates/driftless-cli/tests/media.rs` and below):

- `sp-donor-subs.mkv`: Southpaw DE audio plus an SRT with events at donor 100, 2000, 4000, 6000 and
  7300 s.
- `sp-donor-videocut.mkv`: Southpaw DE with donor 1800-1820 s removed from picture and sound
  (480 px x264, FLAC).

Results (2026-12-09):

| Run | Result |
|-----|--------|
| Southpaw, sidecar pipeline, ffmpeg muxer (Linux) | PASS, median 0.3 ms, p95 5.0 ms; interleaving 0.34 s |
| Wild Robot, copy path `--no-fill --nudge-ms 40` (Linux, ffmpeg) | PASS against +40 ms, median 0.7 ms; interleaving 0.27 s |
| Southpaw + DE + `sp-donor-subs.mkv`, `--add D2:s0` (two donors, one output) | PASS; all five subtitle events within 0.3 ms of the plan's piecewise map (speed, seven segments, credits +17.833 s) |
| Wild Robot copy path, mkvmerge (auto, Windows, MKVToolNix 103) | PASS, median 0.7 ms; interleaving 0.49 s |
| Southpaw two donors + subtitles, `--muxer mkvmerge` (Windows) | PASS, median 0.3 ms; subtitle times identical to the ffmpeg run; interleaving 0.92 s |
| `sp-donor-videocut.mkv` | cut scene placed by the picture at 1809.22 s (audio-side truth 1809.18 s, one frame); the audio alone gives ±14 s. The credits "gap" (audio-only shift) stays with the audio placement |
| `batch` dry run, both sets symlinked into target/donor folders | both pairs found by title; language `ger` from the `_DE` file names |
