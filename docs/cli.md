# CLI

```
driftless analyze TARGET DONOR [options] [--json]
driftless mux     TARGET DONOR [options] [-o OUT] [--lang L] [--title T] [--threshold-ms 40]
                               [--keep-failed] [--force] [--report FILE]
driftless verify  OUTPUT --target TARGET [--track N] [--target-track N] [--threshold-ms 40] [--json]
```

`TARGET` is the release whose video is kept, `DONOR` the one carrying the dub. Progress goes to
stderr (`-q` silences it); results to stdout.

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

## mux

- Output: `<target stem>.<lang>.mkv` next to the target unless `-o`. Existing files need `--force`.
- Language: `--lang` (any ISO 639 form or English name), else the donor track's tag, else a guess
  from the donor file name (`Film_DE.mp4`, `Film.German.mkv`). Stored as ISO 639-2/B (`ger`).
- The file is written as `<output stem>.partial.mkv`, verified, then renamed. A failed verification
  deletes it (`--keep-failed` renames it to `*.FAILED.mkv`).
- `--report FILE` writes `{analysis, plan, verification}` as JSON.

## Exit codes

| Code | Meaning |
|------|---------|
| 0 | success (mux/verify: verification passed) |
| 1 | error (missing tool, unreadable file, no match found, ...) |
| 2 | verification failed |

## JSON

`analyze --json` prints `{analysis, plan}`. Field reference: the `Serialize` types in
`driftless-core` (`analyze::Analysis`, `plan::Plan`, `verify::Verification`). Key fields:
`analysis.speed` (`factor`, `exact {num, den}`), `analysis.offset`, `analysis.segments[]`
(`start`, `end`, `offset`), `analysis.probes[]` (`donor_time`, `target_time`, `offset`, `residual`,
`segment_residual`, `r`, `confident`), `analysis.stats` / `linear_stats`.
