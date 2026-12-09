# CLI

```
driftless                          # terminal UI (same as `driftless tui`)
driftless tui     [TARGET] [DONOR]
driftless analyze TARGET DONOR [shared] [track] [--json]
driftless mux     TARGET DONOR [shared] [track] [--threshold-ms 40] [--keep-failed] [--force]
                               [--integrity] [--report FILE]
driftless verify  OUTPUT --target TARGET [--track N] [--target-track N] [--expect-ms 0]
                               [--threshold-ms 40] [--integrity] [--json]
```

`TARGET` is the release whose video is kept, `DONOR` the release (or plain audio file) carrying the
dub. Progress goes to stderr (`-q` silences it); results to stdout. Ctrl-C cancels cleanly (ffmpeg
stopped, partial file deleted); a second Ctrl-C exits at once.

## Shared options (analyze, mux)

| Option | Default | Meaning |
|--------|---------|---------|
| `--target-track N` | default-flagged, else first | target audio track used as reference (0-based among audio tracks) |
| `--donor-track N` | first language the target lacks, else first untagged, else 0 | donor track to add |
| `--ref-track N` | donor track in the target reference's language, else the dub | donor track used for analysis |
| `--speed R` | detect | force the speed factor (`1001/1000`, `25/24`, `1.0005`) |
| `--step S` | 10 | seconds between fine probes |
| `--linear` | off | one offset for the whole film even when edit steps were found |
| `--no-cache` | off | do not read or write cached envelopes |

## Track options (analyze, mux)

| Option | Default | Meaning |
|--------|---------|---------|
| `-o, --output` | `<target stem>.<lang>.mkv` next to the target | output (always Matroska) |
| `--lang L` | donor tag, else guessed from the donor file name | any ISO 639 form or English name; stored as 639-2/B (`ger`) |
| `--title T` | language name | track title |
| `--codec C` | `auto` | `auto`: copy the donor packets when speed is 1, there is one segment, the offset is not negative and nothing is filled, otherwise FLAC. Also `copy`, `flac`, `aac`, `ac3`, `eac3`, `opus` |
| `--bitrate B` | ~96k per channel | lossy codecs only |
| `--sample-rate N` | 48000 | re-encoded tracks; `0` keeps the donor's (Opus is always 48 kHz) |
| `--default` | off | new track becomes the default audio track (only the default flag of the others is cleared) |
| `--nudge-ms N` | 0 | manual shift on top of the measurement (positive delays the dub); verification expects it |
| `--no-fill` | off | leave stretches without dub (before it starts, after it ends, scenes it lacks) silent instead of filling them with the target's original audio |

## mux

- Existing outputs need `--force`; the output may not be an input file.
- Written as the dotfile `.<output stem>.partial.mkv` (media servers ignore it), verified, then
  renamed. A failed verification deletes it (`--keep-failed` renames it to `*.FAILED.mkv`).
- `--integrity` also hashes every copied stream of target and output (`ffmpeg -f streamhash`) and
  requires them to match; this reads both files completely.
- `--report FILE` writes `{analysis, plan, verification}` as JSON.

## tui

Files and options on top, the offset chart (live during analysis and verification) and the plan
or result on the right, progress and log at the bottom.

| Key | Action |
|-----|--------|
| Tab / Shift+Tab, ↑ / ↓ | move between fields |
| typing, Backspace, Ctrl+U | edit text fields |
| Enter on an empty path, F2 | browse (folders and media files only; the output field picks a folder) |
| Enter / Space / ◂ ▸ | toggle or cycle (codec, default track, single offset, fill gaps) |
| F5 | analyze |
| F6 | mux + verify, after a confirmation |
| F3 | chart: deviation from a single offset (ms) / raw offset curve (s) |
| Esc | cancel the running step |
| F1 | help |
| Ctrl+Q | quit (cancels first) |

Option changes after an analysis re-plan instantly; only a new file or dub track needs F5 again.

## Exit codes

| Code | Meaning |
|------|---------|
| 0 | success (mux/verify: verification passed) |
| 1 | error (missing tool, unreadable file, no match found, ...) |
| 2 | verification failed |
| 130 | cancelled |

## JSON

`analyze --json` prints `{analysis, plan}`. Field reference: the `Serialize` types in
`driftless-core` (`analyze::Analysis`, `plan::Plan`, `verify::Verification`,
`pipeline::MuxResult`). Key fields: `analysis.speed` (`factor`, `exact {num, den}`),
`analysis.offset`, `analysis.segments[]` (`start`, `end`, `offset`, `first_probe`, `last_probe`),
`analysis.gaps[]` (`start`, `end`, `kind` lead/cut/tail, `uncertainty`), `analysis.fill_gain_db`,
`analysis.probes[]` (`donor_time`, `target_time`, `offset`, `residual`, `segment_residual`, `r`,
`confident`), `analysis.stats` / `linear_stats`, `plan.codec`, `plan.codec_reason`.
