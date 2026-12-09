# Roadmap

| Phase | Scope | State |
|-------|-------|-------|
| 1 | core + CLI: offset, speed (fps-derived candidates, measured), mux, verify; `analyze`/`mux`/`verify` | done |
| 1+ | piecewise offsets for edit steps (levels + step placement at ~0.25 s) | done (basic) |
| 2 | TUI (ratatui): file picking, progress, live offset-curve plot, confirm before mux, verification view | next |
| 3 | different edits: frame-accurate step placement (scene cuts / silence), gap filling with original audio, cuts longer than ±2 s | open |
| 4 | Windows GUI (egui/eframe, single .exe): waveform/offset view, manual nudge | open |

## Ideas and open points

- mkvmerge backend (`--sync TID:ms,p/q`) when installed: lossless copy of the dub for constant-offset
  plans instead of FLAC.
- Codec choice for the new track (`--codec flac|opus|aac`), and copying the original when speed is 1
  and there is one segment.
- Batch mode for seasons (pair files by episode number).
- Gap filling: where the donor lacks content (cut scenes), fill with the target's original audio
  instead of silence.
- Step placement snapped to silence or a video scene cut, so a jump never lands mid-word.
