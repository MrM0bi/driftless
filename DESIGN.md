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
- Mode switch beside the name: Single / Batch as one 28 px segmented control on the ground colour,
  the chosen side raised (not accent: it is a place, not an action).
- Batch mode keeps single mode's frame: the left panel holds the folders (target, donor folders,
  output; before any folder, the expected layout as a drawn file tree with the ways in), the options
  and Run. Where single mode has the player and the timeline, the queue is a table: status, target,
  one column per donor folder (the file as a choice, how it matched), result (where the file goes or
  went, the drift before and after as median and p95, buttons for the drift graph and the folder);
  the drift graph opens across the full width under its row.
- Missing tools (installation check) show as a strip under the header, one line each: "Missing"
  (red ground, the tool cannot be done without) or "Optional" (amber ground), the name, what does not
  work, a "Get it" link and, for optional ones, "Hide" (remembered).
- Step buttons: 10 px before the badge and after the label, whatever the label's length.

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
section names inside a panel. The name in the header is a wordmark, the only place a second face
appears: Schibsted Grotesk Bold 18 (`assets/fonts`, OFL, embedded), lowercase, after the icon's
small-size arcs drawn at 22 px (`icon::brand`); sturdy and compact, calm next to the coloured arcs. Radii 6 (controls) and 8 (cards); cards are flat (border or tint, never
both with a shadow); no one-sided bars. Icons are drawn (play, pause, skip, check, cross, diamond),
never font glyphs.

## App icon

`assets/icon/driftless.svg`: two tyre tracks drawn as level-meter bars that rise and fall in step, in
the donor teal and violet on the ground colour, at the lower right of a rounded square: drift as a
car skid and as two audio tracks that stay together. At 16 and 24 px the bars blur, so those sizes
use `driftless-small.svg` (the same arcs as solid strokes). `driftless.ico` (16-256) and the PNGs
are renders of these two; the .ico becomes the .exe icon (`build.rs`, `zig rc`), the 256 px PNG the
window icon. `wordmark-dark.svg` / `wordmark-light.svg` (README header) put the icon beside the
wordmark, its letters converted to paths (no font needed), with light or dark letters per theme.

README screenshots (`assets/screenshots/`) come from the GUI's smoke mode at 1440×900 and a 150×42
TUI capture, on *Tears of Steel* (CC BY) and a 25 fps copy of it; no frames from other films.

## Motion

None beyond state: progress bars, spinner while reading tracks, the playhead.
