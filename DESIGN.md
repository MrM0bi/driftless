# Design

The GUI's visual system. Tokens live in `crates/driftless-gui/src/theme.rs` (the source of truth);
this file records the decisions behind them. Product context: `PRODUCT.md`. The TUI follows the same
structure and vocabulary within a terminal's means.

## Scene and mode

One person at a desk, often in a dim room, judging picture and lip sync. An operating surface:
familiar controls, scanability and calm beat expression. Hence a neutral dark workspace (as in video
editors, so the picture reads true) and restrained colour.

## Structure

- Step strip in the header: Sources → Analysis → Output and verify. Only the current step's
  decisions are on screen; detail (codec reasons, all checks, the log) is one click away.
- Left: the step panel (420 px). Right: player above the timeline, always visible, because the
  timeline is the shared workspace of every step.
- The timeline's lanes share one time axis: ruler with check markers, picture, target audio, one lane
  per donor, measurements.

## Colour roles

| Role | Use |
|------|-----|
| Ground, panel, raised, bar | four neutral layers, cool-tinted greys |
| Accent (blue) | primary action, current step, current selection, play button; nothing else |
| Donor hues (teal, violet, rose, lime) | identify a donor everywhere: card dot, lane, track tags |
| Fill (amber hatch) | original audio filling a gap |
| Warning (amber) | spots to check; diamonds on the ruler and in the list |
| Good / bad | verification result only |

## Type and shape

egui's default proportional face for UI, monospace only for measurements and timecodes; sizes
11.5 (small labels), 13.5 (body), 15 (results), 19 (step heading). Uppercase small labels only for
section names inside a panel. Radii 6 (controls) and 8 (cards); cards are flat (border or tint, never
both with a shadow); no one-sided bars. Icons are drawn (play, pause, skip, check, cross, diamond),
never font glyphs.

## Motion

None beyond state: progress bars, spinner while reading tracks, the playhead.
