# Roadmap

| Phase | Scope | State |
|-------|-------|-------|
| 1 | core + CLI: offset, speed (fps-derived candidates, measured), mux, verify; `analyze`/`mux`/`verify` | done |
| 1+ | ideas merged from the surveyed tools (below) | done |
| 2 | TUI (ratatui): file picking, progress, live offset plot, options, confirm before mux, verification view, cancel | done |
| 3 | different edits: frame-accurate step placement (scene cuts), gap filling with original audio, cuts longer than ±2 s | next |
| 4 | Windows GUI (egui/eframe, single .exe): waveform/offset view, manual nudge, listen | open |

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
| Audio-only donors | remuxy, EternalDub | works through the same pipeline |
| Self-verification, failed output never left behind | dubmux, remuxy | `pipeline.rs` |
| TUI layout: files with one-line summaries, options, progress, log, cancel | remuxy | `tui/` |

## Open ideas

- **Gap filling** (EternalDub): where the dub lacks content (cut scenes, the logo before the dub
  starts), insert the target's original audio, level-matched, instead of silence.
- **Video-checked splices** (EternalDub, avsync): place large splices on the exact frame of a scene
  cut, using the donor's video when it has one.
- **Batch mode for seasons** (dubmux): pair files by `SxxEyy`, skip episodes that already have the
  language, `--dry-run` pairing first.
- **Interleave check** (remuxy, EternalDub): confirm the new track is written near its video in the
  file (some TVs stall otherwise).
- **Center-free analysis downmix** (remuxy): leave out the dialogue centre channel of 5.1/7.1
  references when measuring a dub against an original.
- **mkvmerge backend** when installed; **listen preview** of a splice (EternalDub F8/F9), natural in
  the GUI.
