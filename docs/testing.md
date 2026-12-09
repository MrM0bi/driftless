# Testing

## Unit tests

`cargo test`: synthetic signals only (correlation, warping, fitting, segmentation, routing, filter
strings, language codes, ffprobe parsing) and TUI rendering/key handling on ratatui's
`TestBackend`. No media, no ffmpeg needed.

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
| 1:45 - 2:00 | +11.031 s |
| 2:00 - end (credits) | +11.440 s |

Segmented residual: median 0.4 ms, p95 5 ms. A single offset leaves 57 % of probes outside 30 ms.

End to end (`mux`, then verification): **PASS**, 100 % of 386 confident probes within 40 ms,
median 0.4 ms, p95 5.0 ms, max 11.2 ms.

`driftless verify Southpwd_EN.DE.mkv --target Southpaw_EN.mp4` (dubmux, constant offset): **FAIL**,
55 % within 40 ms, median 24 ms, p95 80 ms; the worst probes sit at +80-93 ms between 0:54 and 1:20,
the edit step a single offset cannot follow.

`--codec aac --default`: **PASS**, median 0.3 ms, p95 5.0 ms (before the encoder-priming fix the
median was a constant 21 ms, which verification rejected); the new track is the only default.

An audio-only donor (`Southpaw_DE.m4a`, the DE track stream-copied out of the MP4) gives the same
speed, segments and residuals; the language is still guessed from the file name.

### Set 2: The Wild Robot (reverse direction)

| File | Role | Facts |
|------|------|-------|
| `The Wild Robot_(2024)_WEBDL-2160p.mkv` | target | HEVC 23.976 fps, E-AC3 5.1 eng, 6106.72 s, subtitles |
| `The Wild Robot_DE.mp4` | donor | H.264 **24 fps**, AAC 2.0, 6101.17 s |

The frame rates suggest slowing the donor by 1000/1001, but **the audio runs at the target's speed**:
speed 1 wins the coarse search 21/24 vs 1/24, and a constant offset of **-0.025 s** fits the whole
runtime (p95 residual 0.6 ms). The donor's video was re-timed to 24 fps without touching its audio.

End to end: **PASS**, 99 % of 394 confident probes within 40 ms, median 0.2 ms, p95 0.4 ms (three
low-correlation outlier probes, worst 273 ms at r 0.30).

`--nudge-ms 40` makes the offset +15 ms, so `auto` stream-copies the AAC: **PASS** against the
expected 40 ms (median 0.7 ms), and `--integrity` finds the video and original audio bit-identical.
