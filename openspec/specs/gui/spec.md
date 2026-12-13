# gui Specification

## Purpose
A native desktop front end (egui/eframe) over the same core pipeline as the CLI and TUI, built for
inspecting every film before muxing. Windows and Linux are targets: on Windows one `.exe` without a
console window and without extra DLLs, on Linux one binary (X11 or Wayland; file dialogs through the
XDG desktop portal). macOS later.

## Requirements

### Requirement: Single portable executable

`driftless-gui.exe` SHALL need only system DLLs, open no console window (also not for the ffmpeg
subprocesses), and find ffmpeg/ffprobe through `DRIFTLESS_FFMPEG`/`DRIFTLESS_FFPROBE`, next to the
executable or in its `ffmpeg` folder, then on PATH. Missing tools SHALL be reported with what to do
(see install-check).

#### Scenario: ffmpeg next to the exe
- **WHEN** ffmpeg.exe and ffprobe.exe sit next to driftless-gui.exe
- **THEN** those copies are used even if others are on PATH

### Requirement: Three steps, one decision set at a time

The window SHALL show a step strip (Sources → Analysis → Output and verify), the current step's
panel on the left, and the player above the timeline on the right. The step panel (default about 560 px) and the
timeline (default about 30 % of the window) SHALL be adjustable by dragging (taller timelines grow the picture, audio and
measurement lanes); content wraps instead of widening the panel. Each step SHALL offer only its
own decisions: track ticks only in Sources. The header SHALL show, while working, the job, a
progress bar, percent, stage and elapsed time; otherwise a short status (per donor speed and
segments and the spots to check, or the verification verdict with medians) and how long the last
job took. A step SHALL be reachable once
its inputs exist (Analysis after an analysis, Output with a valid plan); changing the files returns
to Sources.

#### Scenario: Reaching the output
- **WHEN** both donors are analyzed and the plan is valid
- **THEN** "Next: output" and the third step are enabled

### Requirement: Sources with per-track ticks

Files SHALL be added by native dialog, path entry (outside Windows, for desktops without a dialog
portal), dropping onto the window
or command-line arguments (first the target, then donors). Each file SHALL be a card with one
checkbox per audio and subtitle track and, per audio track, an "analysis" mark for the track the
measurement uses on that side (automatic by default: a language both sides share; pinning one
re-analyzes): target tracks ticked by default, per donor the first audio
language the target lacks. A donor with nothing ticked takes no part; any number of donors go into
one output.

#### Scenario: Two donors
- **WHEN** a target and two donors are dropped
- **THEN** three cards appear, and Analyze analyzes every donor with ticked tracks

### Requirement: Analysis with spots to check

The analysis step SHALL show per donor the speed, segments, residual statistics and stretches
without dub (drifting segments with their offset at both ends), with that donor's nudge (whole
dub, and per segment in a list), its sensitivity slider (one offset … every change) and drift choice
(auto, off, always) with "Use the defaults" when it has its own, an "Analysis settings" section
(the defaults for every donor, measurements per segment, shortest segment, measurement confidence,
interval and window; the last three need a new analysis), the gap-filling switch, and a
"To check" list: cut scenes placed only to more
than ±0.5 s (warning), cut scenes placed by the picture, and short segments. Choosing an entry SHALL
move the player there and play.

#### Scenario: Southpaw's credits gap
- **WHEN** the analysis of Southpaw finishes
- **THEN** "Cut scene near 1:59:40, placed to ±7 s" is listed first and plays from there when chosen

### Requirement: Timeline

The timeline SHALL show a ruler with the check markers, picture thumbnails, the target's audio
level, one lane per donor (segments in the donor's colour, hatched where the original audio fills
in), and a measurement lane with a ms axis (per-probe drift vs one offset, the planned levels labelled
with their drift; after a mux the verification's corrected measurements drawn over the dimmed
originals), with the playhead. A taller timeline grows the measurement lane, not the picture; the separator between the
track lanes and the drift viewer can be dragged. Donor lanes show the dub's waveform placed through
the plan. Shift+scroll moves the drift viewer's range, Ctrl+Shift+scroll scales it, double-click fits it;
segment edges show as splice marks across the donor lane and dotted guides through the drift viewer;
planned levels within a second stay in view, and the segment a nudge works on is highlighted in the
donor lane and the drift viewer. The timeline has priority over the player: it can take all but a
strip of the window. Click SHALL move the playhead, drag pan, scroll zoom.
The measurement lane SHALL open on the central 80 % of the probes.

#### Scenario: Edit steps visible
- **WHEN** Southpaw is analyzed
- **THEN** the measurement lane shows the step levels within about 100 ms and the credits level as
  an off-scale label

### Requirement: Built-in player

The player SHALL play the target's picture with, selectable at any time without a gap: each added
audio track as it will be muxed (rendered by the mux's own router from a seek), the target's
original audio, or the dub and the original alternating every 2 s. Its one strip SHALL hold, left, previous/next
spot, play/pause (Space) and a ±5 s loop pinned where it was turned on (skips and frame steps do not move it); centre, the nudge of the heard dub's donor for the whole
dub or the segment at the playhead, re-planning immediately; right, a segmented choice of every
output audio track in output order (target tracks as they are, added tracks as they will be muxed;
the fill follows the track heard now, also while A/B alternates, the chosen one outlined) and, apart, an A/B toggle alternating with the original (or the first dub) every 2 s. The
picture SHALL follow the audio clock corrected by the device latency.

#### Scenario: Listening to a nudge
- **WHEN** the nudge of D1 changes while playing
- **THEN** the plan is rebuilt and playback continues at the same position with the new offset

### Requirement: Player keys, compare mode and indicators

← and → SHALL jump 5 s, `,` and `.` step one frame (paused), Space play/pause, F11 fullscreen.
A compare mode SHALL show the target's and the heard donor's picture in the same player, the donor
placed through the plan, split vertically or horizontally by a draggable line, each side labelled;
with more than one donor with video, two pickers SHALL choose the sides (the target or any donor).
While looping, a chip
SHALL give the range and the timeline SHALL shade and bracket it. Choosing a spot to check SHALL
start playback 10 s before it.

#### Scenario: Comparing at a scene
- **WHEN** compare is on at 1:59:30 of Southpaw
- **THEN** both halves show the same moment of the same shot

### Requirement: Output and verification

The output step SHALL show the file (name, folder, Save as), the tracks in output order
with a grip per row that drags a track to another place among those of its kind (a line shows where it lands), a "default" switch per audio track and, per track (target and added), a language combo box
(type-to-filter, Enter picks; known languages and Undetermined) and an editable title, the expected
size of each added audio track, the audio format (every codec with what the added audio would come
to; choices the plan refuses greyed out), the muxer and threshold, more options on request (muxer, threshold, strict interleaving, keeping a failed output as `*.FAILED.mkv` (remembered), removing chapters or attachments), and Mux + verify, asking before replacing an existing file. The result SHALL show
PASS, UNVERIFIED (amber: written, but a track's sync could not be measured) or FAIL, one line per added audio track, the fixes driftless applied and the muxer's warnings,
the failed checks, on request every check, and before
and after: the target's tracks and size next to the written file's (probed), removed and new tracks
marked; then Open folder or Next film.
Cancel, and closing the window while a job runs, SHALL cancel the job before the window closes.

#### Scenario: Closing during a mux
- **WHEN** the window is closed while muxing
- **THEN** the job is cancelled, no partial or sidecar file remains, and the window closes afterwards

### Requirement: Unattended smoke test

With `DRIFTLESS_GUI_SMOKE=<dir>` the GUI SHALL screenshot the sources step, analyze, screenshot the
analysis; with `_PLAY` play the first spot to check and screenshot it; with `_OUT=<file>` screenshot
the output step, mux and verify into that file and screenshot the result; then close. The log
(with the player's position and frame time) goes to `<dir>/log.txt`. With `_BATCH=1` it
starts in batch mode and the arguments are folders (target folder, donor folders; `_OUT` the output
folder): it screenshots the queue (without folders only that: the folder layout), runs it,
screenshots it while running, when done and with the drift graphs open, then closes.

#### Scenario: Smoke run
- **WHEN** `DRIFTLESS_GUI_SMOKE=dir driftless-gui TARGET DONOR...` runs
- **THEN** dir contains the screenshots and the log, and the process exits 0

### Requirement: Clearing the envelope cache

The log panel SHALL show the envelope cache's size and a "Clear cache" button, disabled while a job
runs. Clearing SHALL delete every cache entry, log what it freed and update the size shown.

#### Scenario: Clear from the GUI
- **WHEN** the user opens the log and clicks "Clear cache" with no job running
- **THEN** the cache is emptied, the log says how much was freed and the size reads 0 MB
