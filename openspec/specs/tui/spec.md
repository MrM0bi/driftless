# tui Specification

## Purpose
An interactive terminal front end over the same core pipeline as the CLI.

## Requirements

### Requirement: Start and file selection

`driftless` without a subcommand (or `driftless tui [TARGET] [DONOR]`) SHALL start the TUI. Path
fields SHALL accept typing and a folder browser that lists only folders and media files; each chosen
file SHALL be probed and summarised on one line (duration, video, audio tracks with language).

#### Scenario: Prefilled files
- **WHEN** `driftless tui TARGET DONOR` starts
- **THEN** both files are probed and summarised without further input

### Requirement: Analysis with live plot

F5 SHALL run the analysis on a worker thread with stage and percentage, plot fine probes as they
arrive, and afterwards show the plan, the statistics and warnings. F3 SHALL switch between the
deviation from a single offset (ms) and the raw offset curve (s).

#### Scenario: Edit steps are visible
- **WHEN** the analysis finds segments
- **THEN** the chart shows the probes and the segmented plan as a step line

### Requirement: Options re-plan without re-analysis

Language, codec, nudge, default flag, single-offset mode, output and threshold SHALL rebuild the plan
immediately; only a changed file or dub track SHALL require a new analysis.

#### Scenario: Switching codec
- **WHEN** the codec is cycled after an analysis
- **THEN** the plan panel shows the new codec and reason at once

### Requirement: Confirmed mux and result

F6 SHALL ask for confirmation (warning when the output exists) before muxing, show verification
probes live, and finish with PASS/FAIL, the checks and where the file is. Esc SHALL cancel the
running step; Ctrl+Q SHALL cancel and quit.

#### Scenario: Declined confirmation
- **WHEN** any key but `y`/Enter answers the confirmation
- **THEN** nothing is written
