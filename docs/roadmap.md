# Roadmap

| Phase | Scope | State |
|-------|-------|-------|
| 1 | core + CLI: offset, speed (fps-derived candidates, measured), mux, verify; `analyze`/`mux`/`verify` | done |
| 1+ | ideas merged from the surveyed tools (below) | done |
| 2 | TUI (ratatui): file picking, progress, live offset plot, options, confirm before mux, verification view, cancel | done |
| 3 | different edits: wide search (scenes cut or added, up to ±5 min), gap filling with original audio, two-pass step location, pruning of false levels | done |
| 4 | Windows GUI (egui/eframe, single .exe): files by dialog or drop, live offset plot with segments and gaps, options and nudge, confirm, verification view, cancel | done |
| 5 | several donors into one output with track selection (target audio/subtitles kept, donor audio/subtitles added; subtitles retimed), mkvmerge backend, interleave check, cut scenes placed by the picture, batch mode, release automation | done |
| 6 | GUI redesign: steps (sources → analysis → output), per-track ticks for several donors, spots to check, timeline lanes, built-in player (picture + dub/original/alternating, nudge, loop) | done |
| 7 | TUI derived from the new GUI | done |
| 8 | expected size per added audio track, audio format visible in GUI and TUI, 16-bit FLAC from lossy donors | done |
| 9 | `driftless TARGET DONOR...` muxes directly (no subcommand), clearer help with examples | done |
| 10 | MCP server for AI agents (`driftless mcp`: find, probe, analyze, mux, verify, batch as jobs) | done |
| 11 | GUI on Linux (portal file dialogs, show in folder, narrow-window layout); macOS later | done |
| 12 | batch mode in the GUI and TUI: folders run as a queue, fuzzy episode/title pairing, manual pairing, drift graphs (one runner with `driftless batch`) | done |
| 13 | ~~movie frames in the TUI~~ (dropped 2026-12-10: the TUI stays text; pictures are the GUI's) | dropped |

## Merged from the surveyed tools

| Idea | From | Where |
|------|------|-------|
| Speed candidates from fps, decided by measurement | dubmux lesson, remuxy | `analyze.rs` coarse search |
| Anchor track (original vs original) | dubmux, remuxy, EternalDub | `pick_donor_ref` |
| Piecewise segments with located steps | dubmux, remuxy, EternalDub | `analyze.rs` segments |
| Cut steps in a pause of the dub | remuxy, EternalDub (magnet) | `snap_to_quiet` |
| Copy the dub untouched when nothing must change; codec choice | remuxy | `Plan::build`, `mux::render_copy` |
| Bit-identical proof of copied streams | EternalDub | `verify::integrity` |
| Default-track option, dotfile partial, cover art and disc PCM handling | remuxy | `mux.rs` |
| Manual nudge, verification expecting it | remuxy (`--offset`), EternalDub | `--nudge-ms` |
| Original audio where the dub lacks a stretch, level-matched | EternalDub | gaps, `mux::route` |
| Audio-only donors | remuxy, EternalDub | works through the same pipeline |
| Self-verification, failed output never left behind | dubmux, remuxy | `pipeline.rs` |
| TUI layout: files with one-line summaries, options, progress, log, cancel | remuxy | `tui/` |

## Open ideas

- ~~**Sloped segments**~~ (drift inside a segment): done Dec 2026 (`fit::partition`, drifting
  segments rendered by fractional reads).

- ~~**Center-free analysis downmix**~~ (remuxy): tried 2026-12-10, rejected: fewer confident
  measurements on both test sets (numbers in `docs/algorithm.md`, Features).
