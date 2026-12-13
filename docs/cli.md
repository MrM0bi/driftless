# CLI

```
driftless TARGET DONOR... [options] # mux (same as `driftless mux`, every mux option works)
driftless [FILE]                   # terminal UI (same as `driftless tui`)
driftless tui     [TARGET] [DONOR...]
driftless mcp                      # MCP server on stdin/stdout for AI agents (docs/agents.md)
driftless doctor  [--json]         # is everything installed? where to get what is missing
driftless cache clear [--json]     # delete the envelope cache
driftless analyze TARGET DONOR... [analysis] [tracks] [--json]
driftless mux     TARGET DONOR... [analysis] [tracks] [--threshold-ms 40] [--keep-failed] [--force]
                                  [--integrity] [--report FILE]
driftless batch   TARGET_DIR DONOR_DIR... [--out-dir DIR] [--dry-run] [analysis] [tracks] [mux options]
driftless verify  OUTPUT --target TARGET [--track N] [--target-track N] [--expect-ms 0]
                                  [--threshold-ms 40] [--json]
```

`TARGET` is the release whose video is kept. Each `DONOR` is another release (or a plain audio file)
carrying a dub or subtitles; every donor is analyzed against the target on its own, and everything
goes into **one** output. Progress goes to stderr (`-q` silences it); results to stdout. Ctrl-C
cancels cleanly (ffmpeg stopped, partial and sidecar files deleted); a second Ctrl-C exits at once.

## Tracks

Tracks are named `T:a1` (target audio 1), `D2:s0` (subtitles 0 of the second donor): file, then `a`
or `s` and the 0-based position among that file's tracks of the kind.

| Option | Default | Meaning |
|--------|---------|---------|
| `-o, --output` | `<target stem>.<langs>.mkv` next to the target | output (always Matroska) |
| `-a, --add D1:a0` | per donor: first audio language the target lacks | donor tracks to add (repeatable). A donor with at least one `--add` contributes exactly those tracks; subtitles only via `--add` |
| `--keep-audio` | `all` | target audio tracks to keep: `all`, `none` or `0,2` |
| `--keep-subs` | `all` | target subtitle tracks to keep |
| `--lang L` | track tag, else guessed from the donor file name | `ger` for every added audio track, `D1:a0=ger` / `D2:s0=fre` for one added track, `T:a0=eng` to retag a kept target track; `und` = undetermined. Any ISO 639 form or English name; stored as 639-2/B |
| `--title T` | source title, else the language name | same forms as `--lang` (target tracks too) |
| `--codec C` | `auto` | added audio: `auto` copies the donor packets when speed is 1, there is one segment, the offset is not negative and nothing is filled, otherwise FLAC (lossless: 16 bit from a lossy donor, about 0.4 GB per stereo dub over a film; 24 bit from TrueHD, DTS, FLAC or PCM; the plan shows each track's expected size). Also `copy`, `flac`, `aac`, `ac3`, `eac3`, `opus` |
| `--bitrate B` | ~96k per channel | lossy codecs only |
| `--sample-rate N` | 48000 | re-encoded tracks; `0` keeps the donor's (Opus is always 48 kHz) |
| `--default [TRACK]` | target flags kept | without a value: the first added audio track becomes default; or name one (`D1:a0`, `T:a1`). Only default flags change |
| `--nudge-ms N` | 0 | manual shift on top of the measurement (positive delays): `40` for every donor, `D2=40` for one; verification expects it |
| `--no-fill` | off | leave stretches without dub (before it starts, after it ends, scenes it lacks) silent instead of filling them with the target's original audio |
| `--muxer M` | `auto` | `auto`: mkvmerge when installed and the target is Matroska, else ffmpeg. Also `ffmpeg`, `mkvmerge` |
| `--segment-nudge-ms D1:3=40` | none | extra nudge for one segment of a donor's plan (segments numbered from 1 as in the report); verification expects it |
| `--strict-interleave` | off | ffmpeg `-max_interleave_delta 0`: wait for every stream when interleaving (silent audio at stream joins). Applied automatically when ffmpeg warns that it forced the interleaving |
| `--no-chapters`, `--no-attachments` | off | leave the target's chapters / attachments out |
| `--order D1:a0,T:a0,D1:s0` | kept target tracks, then added ones by donor | output track order, per kind (audio among audio, subtitles among subtitles; video stays first): the listed tracks first, in that order, the rest after them in the default order. Every listed track must be in the output |

Subtitles of a donor are retimed with the same map as its audio (speed and every edit step);
`mov_text` becomes SRT.

## Analysis options

| Option | Default | Meaning |
|--------|---------|---------|
| `--target-track N` | default-flagged, else first | target audio track used as reference (0-based among audio tracks) |
| `--ref-track N` | donor track in the target reference's language, else the dub | donor track used for analysis |
| `--speed R` | detect | force the speed factor (`1001/1000`, `25/24`, `1.0005`) |
| `--step S` | 10 | seconds between fine probes |
| `--window S` | 15 | length of a fine probe's window |
| `--min-confidence R` | 0.25 | correlation a probe needs to count |
| `--sensitivity [Dn=]X` | 0.5 | how eagerly the offset is split into segments: 0 = one offset, 1 = every change the probes show; per donor with `D2=0.3` |
| `--drift [Dn=]MODE` | auto | drift (a slowly changing offset) inside a segment: `auto` where it clearly fits, `off`, `on` |
| `--min-segment-probes N` | 3 | fewest supported probes a segment needs |
| `--min-segment-length S` | 30 | shortest segment |
| `--linear` | off | one offset per donor (same as `--sensitivity 0`) |
| `--no-cache` | off | do not read or write cached envelopes |

## mux

- Existing outputs need `--force`; the output may not be an input file.
- Every added track is first written as a hidden sidecar next to the output
  (`.<stem>.partial.d0a1.mka`, `.mks` for subtitles), then the kept target streams and the sidecars
  are muxed into the dotfile `.<output stem>.partial.mkv` (media servers ignore both), verified, then
  renamed. Sidecars are always removed; a failed verification deletes the output (`--keep-failed`
  renames it to `*.FAILED.mkv`). A track whose sync cannot be measured (too few confident probes)
  makes the result UNVERIFIED instead: the output is kept under its name, exit code 3.
- Verification: track counts, video copied, language tags, duration, interleaving (added audio
  within 2 s of the video around it in the file), and per added audio track the sync along the whole
  runtime.
- `--integrity` also hashes every kept target stream in target and output (`ffmpeg -f streamhash`)
  and requires them to match; this reads both files completely.
- The muxer's warnings are printed and kept in the result. Known ffmpeg problems are fixed by muxing
  again: "forced the interleaving" → `-max_interleave_delta 0`; "Too many packets buffered" →
  `-max_muxing_queue_size 9999`.
- `--report FILE` writes `{analyses, plan, verification}` as JSON.

## batch

Pairs every media file in `TARGET_DIR` with one file per `DONOR_DIR` (`D1`, `D2`, ... in order).
Episodes pair by season and episode (`S01E02`, `s1e2`, `S01.E02`, `1x02`), or by the episode number
alone when one side names no season (`E02`, `EP02`, `Episode 2`, `Folge 2`). Films pair by title
(file name without year, resolution, codec and language tags), else by the clearly most similar
title (half the words shared, well ahead of the next file). A donor file matched to several targets
stays with the strongest match. Earlier outputs (`Film.ger.mkv` next to `Film.mkv`) are not targets.
Then per pair: skip if the target already has every language
that would be added, or if the output exists (without `--force`); else analyze, mux and verify like
`mux`. Track options apply to every pair (`--lang ger --title Deutsch` names every added dub, and
counts as its language for the skip and the output name); `-o` is replaced by `--out-dir` (default: next to each
target). `--dry-run` only prints the pairing and what would be done. Ends with a summary table; exit
code 2 if any pair failed verification, 1 if any errored. `--report FILE` writes the table as JSON.

## doctor

Checks what driftless needs and prints one line per item: `ok`, `MISSING` (required) or `optional`,
with where it was found or what does not work without it, and a download link for what is missing.
Checked: ffmpeg (found, runs, has the FLAC encoder and the `setts` filter; AAC, AC3, E-AC3 and libopus
encoders only matter for `--codec`), ffprobe, mkvmerge (optional), on Linux `xdg-open` (optional,
"show in folder"), and an always-`ok` line for the envelope cache (folder, size, file count). Lookup for the tools: `DRIFTLESS_FFMPEG` / `DRIFTLESS_FFPROBE` /
`DRIFTLESS_MKVMERGE`, next to the executable or in its `ffmpeg` folder, then PATH. `--json` prints the
list (`name`, `ok`, `required`, `detail`, `url`). Exit code 1 when something required is missing. The
GUI and the TUI run the same check at start and show what is missing as notices (the GUI adds the
audio output device and, on Linux, the file-dialog portal); optional notices can be hidden for good.

## cache

The analysis caches the decoded audio level of every track it reads, in
`<cache dir>/driftless/cache` (Windows `%LOCALAPPDATA%\driftless\cache`, Linux
`~/.cache/driftless/cache`; about 29 MB per 2 h track, twice that for stereo). Entries unused for
7 days are deleted, then the least recently used ones until at most 2 GB remain: after every
`analyze`, `mux`, `verify` and `batch` (also when the MCP server runs them), and when the GUI or TUI
starts and after each of their mux or batch jobs. `--no-cache` neither reads nor writes it.
`driftless cache clear` deletes every entry and prints what it freed (`--json`:
`{ "files": N, "bytes": B }`); the GUI's log panel has the same as a button.

## tui

The GUI's flow in a terminal (at least 100×28, true colour): the step strip on top (Sources →
Analysis → Output and verify), the step panel on the left, a playhead strip where the GUI has its
player (the segment under the playhead per donor, the spot to check there, the nudge), and the
timeline below it (target audio, a lane per donor with segment edges and filled gaps, the drift
viewer in braille; after a mux the verification). Files come as arguments (target first), from the
folder browser (`a`), or pasted or dropped onto the terminal. Settings persist in the config folder
(`driftless/tui.json`). No playback: listening happens in the GUI or a player.

Batch mode (F7, or folders as arguments: `driftless tui SEASON/ SEASON-DE/`) is `batch` as a
queue. Before any folder is chosen, the panel shows the folder layout it expects and can create it
(`Targets/`, `Donors/` and `Output/` in a folder you choose; the output folder is then used). Then the target folder, donor folders (`a`, or
paste/drop), the output folder, the options and the pairs are on the left; the right side shows the
selected pair: its donor files and how they were matched, the result and, after a mux, a drift graph
per donor (the analysis against the verification). Each donor folder card has a `Dub` row: `l` picks the
language of the track it adds, `t` its title (empty: automatic), Del resets both. Enter on a pair
chooses its donor files by hand (or leaves the target out); F6 runs the queue, Esc cancels after removing the running pair's partial
output.

| Key | Action |
|-----|--------|
| F2 F3 F4 | steps (each once its inputs exist) |
| F5 / F6 | analyze / mux + verify (asks before replacing a file); in batch mode F6 runs the queue |
| F7 | single film, or a batch: folders paired and run as a queue |
| ↑ ↓, Tab, PgUp PgDn Home End | move between rows |
| Enter / Space | open, edit, go to a spot / tick, toggle, cycle, choose the default track |
| a, Del | add a file / remove the file under the cursor |
| m | the analysis measures this audio track (again: automatic) |
| ← → (Shift: 1 s), `,` `.` | move the playhead 5 s / 1 s |
| `[` `]` | previous / next spot to check |
| z x w | zoom in, out, whole film |
| `-` `+` `0`, s, d | nudge what the strip shows by 10 ms, reset; whole dub or the segment at the playhead; next donor |
| l, t, o, c | language, title of an output track; more options; every check |
| Esc | cancel the running job, close a popup, stop editing |
| F8 / L, F1 / ? | log, keys |
| q, Ctrl+Q | quit (cancels a running job first) |

The mouse does the same: clicks on rows, buttons, steps, key chips and the strip's controls; in the
timeline a click moves the playhead, a drag pans, the wheel zooms; the wheel scrolls the panel.
Moving the cursor onto a nudge row points the strip at that donor or segment.

## Exit codes

| Code | Meaning |
|------|---------|
| 0 | success (mux/verify: verification passed) |
| 1 | error (missing tool, unreadable file, no match found, ...); `doctor`: something required is missing |
| 2 | verification failed |
| 3 | written but unverified: the sync of an added track could not be measured (check it by ear); `batch`: some pair unverified, none failed or errored |
| 130 | cancelled |

## JSON

`analyze --json` prints `{analyses, plan}` (one analysis per donor). Field reference: the
`Serialize` types in `driftless-core` (`analyze::Analysis`, `plan::Plan`, `verify::Verification`,
`pipeline::MuxResult`). Key fields: `analyses[].speed` (`factor`, `exact {num, den}`),
`analyses[].offset`, `analyses[].segments[]` (`start`, `end`, `offset`, `first_probe`,
`last_probe`), `analyses[].gaps[]` (`start`, `end`, `kind` lead/cut/tail, `uncertainty`,
`by_video`), `analyses[].fill_gain_db`, `analyses[].probes[]` (`donor_time`, `target_time`,
`offset`, `residual`, `segment_residual`, `r`, `confident`); `plan.target_audio`,
`plan.target_subs`, `plan.donors[]` (`speed`, `segments`, `gaps`, `audio[]` with `codec`,
`codec_reason` and `est_bitrate`, `subs[]`), `plan.muxer`; `verification.checks[]`, `verification.tracks[]` (per added
audio track: `stats`, `worst`, `probes`).
