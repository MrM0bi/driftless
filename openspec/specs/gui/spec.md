# gui Specification

## Purpose
A native desktop front end (egui/eframe) over the same core pipeline as the CLI and TUI. Windows is
the main target: one `.exe` without a console window and without extra DLLs.

## Requirements

### Requirement: Single portable executable

`driftless-gui.exe` SHALL need only system DLLs, open no console window (also not for the ffmpeg
subprocesses), and find ffmpeg/ffprobe through `DRIFTLESS_FFMPEG`/`DRIFTLESS_FFPROBE`, next to the
executable, then on PATH. Missing tools SHALL be reported in the log with what to do.

#### Scenario: ffmpeg next to the exe
- **WHEN** ffmpeg.exe and ffprobe.exe sit next to driftless-gui.exe
- **THEN** those copies are used even if others are on PATH

### Requirement: File selection

Target and donor SHALL be choosable by native file dialog (Windows), by typing a path, by dropping
files onto the window (onto a file row, or into the first empty slot), or as command-line arguments.
Each file SHALL be probed in the background and summarised on one line.

#### Scenario: Two files dropped at once
- **WHEN** two files are dropped onto an empty window
- **THEN** the first becomes the target, the second the donor, and both are probed

### Requirement: Analysis with live plot

Analyze SHALL run on a worker thread with stage and progress, plot fine probes as they arrive, and
afterwards show the plan, the statistics and warnings. The plot SHALL offer the deviation from a
single offset (ms) and the raw offset curve (s), show the planned segments and the gaps, open on the
central 90 % of the probes (edit steps stay visible next to outliers or the credits) and allow zoom
and pan.

#### Scenario: Edit steps are visible
- **WHEN** the analysis of Southpaw finishes
- **THEN** the plot shows the step levels within about 100 ms and a shaded cut-scene gap near 2:00:00

### Requirement: Options re-plan without re-analysis

Output, language, codec, nudge, default flag, gap filling and single-offset mode SHALL rebuild the
plan immediately; a changed file or dub track SHALL discard the analysis. Codec, threshold, gap
filling, default flag and the last folder SHALL be remembered between runs.

#### Scenario: Dub track changed after analysis
- **WHEN** another donor track is chosen after an analysis
- **THEN** the analysis is discarded and the log asks for a new one

### Requirement: Confirmed mux and result

Mux + verify SHALL ask before overwriting an existing output, show verification probes live, and end
with PASS/FAIL, the checks and the file path. Cancel, and closing the window while a job runs, SHALL
cancel the job (the pipeline removes partial files) before the window closes.

#### Scenario: Closing during a mux
- **WHEN** the window is closed while muxing
- **THEN** the job is cancelled, no partial file remains, and the window closes afterwards

### Requirement: Unattended smoke test

With `DRIFTLESS_GUI_SMOKE=<dir>` the GUI SHALL analyze the files from the command line, save a
screenshot (`analyzed.bmp`) and the log (`log.txt`) to that folder, and close.

#### Scenario: Smoke run
- **WHEN** `DRIFTLESS_GUI_SMOKE=dir driftless-gui TARGET DONOR` runs
- **THEN** dir contains the screenshot and the log, and the process exits 0
