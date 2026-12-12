# tui Specification

## Purpose
An interactive terminal front end derived from the GUI: the same three steps, choices and wording
over the same shared session (`driftless_core::session`), usable by keyboard and by mouse.

## Requirements

### Requirement: GUI layout in a terminal

`driftless` with one file or none (or `driftless tui [TARGET] [DONOR...]`) SHALL start the TUI. It
SHALL show the step strip (Sources → Analysis → Output and verify) with the job's progress or the
status on the right, the current step's panel on the left, a playhead strip where the GUI has its
player, and the timeline below it: a ruler with the spots to check, the target's audio level, one
lane per donor (segment edges, gaps the original audio fills, the nudged segment banded) and the
drift viewer (per-probe drift, planned levels with labels, an ms axis; after a mux the verification
over the dimmed analysis). Terminals smaller than 100×28 SHALL get a message instead.

#### Scenario: Analysis shown
- **WHEN** Southpaw and two donors are analyzed
- **THEN** the panel lists both donors with speed, statistics and nudge, the five spots to check,
  and the drift viewer shows D1's levels labelled with their drift

### Requirement: Same choices as the GUI

Sources SHALL offer per-file cards with a tick per track and the analysis track mark (`m` pins one),
adding files by browser, argument, paste or drop, and removing them. Analysis SHALL offer the nudge
per donor and per segment, per donor the sensitivity (- + in steps of 0.05, 0 back to the defaults)
and drift (Space cycles), the folded analysis settings (defaults and the advanced numbers, - + and
0), the gap-filling switch and the spots to check (Enter
moves the playhead 10 s before the spot and zooms there). Output SHALL offer the file, the tracks in
output order with default, language (filtered list), title, moving a track up or down among those
of its kind (Shift-↑/↓, also `K`/`J`) and the expected size of added audio,
the audio format (cycled with its size; choices the plan refuses skipped), more options (muxer,
threshold, strict interleaving, keeping a failed output, removing chapters or attachments), Mux + verify with a confirmation
before replacing a file, the result with fixes and checks, and before and after.

#### Scenario: Renaming a track
- **WHEN** `l`, `ger`, Enter and `t`, a title, Enter are pressed on an added track
- **THEN** the plan carries that language and title and the written file has them

### Requirement: Keyboard and mouse

Every action SHALL have a key shown in the footer or the help; every row, button, step, key chip and
strip control SHALL also work by click; in the timeline a click SHALL move the playhead, a drag pan
and the wheel zoom. `-` `+` `0` SHALL nudge what the strip shows (its donor, whole or the segment at
the playhead); moving the cursor onto a nudge row SHALL point the strip at it.

#### Scenario: Nudging a segment
- **WHEN** the cursor moves onto segment 5's row of D1 and `-` is pressed
- **THEN** the playhead moves into segment 5 and that segment's nudge becomes -10 ms

### Requirement: Jobs and quitting

Esc SHALL cancel the running job; q and Ctrl+Q SHALL quit, cancelling a running job first.

#### Scenario: Quitting while muxing
- **WHEN** q is pressed during a mux
- **THEN** the job is cancelled, no partial file remains, and the TUI exits afterwards
