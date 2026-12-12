# sync-analysis Specification

## Purpose
Measure how the donor's audio maps onto the target's timeline (speed, offset, edit-step segments)
from the two files alone, without manual pre-alignment.

## Requirements

### Requirement: Speed is chosen by measurement among exact candidates

The system SHALL test the frame-rate ratio `target_fps / donor_fps` and the known conversions
(1, 1001/1000, 1000/1001, 25/24, 24/25, 25025/24000, 24000/25025) by coarse whole-file correlation
and SHALL pick the candidate whose windows agree best, regardless of the frame-rate flags.

#### Scenario: NTSC-rate donor for a 24 fps target
- **WHEN** the donor is 23.976 fps, the target 24 fps and the audio confirms it
- **THEN** the speed is exactly 1001/1000

#### Scenario: Frame-rate flags disagree with the audio
- **WHEN** the fps ratio suggests 1000/1001 but the audio matches at speed 1
- **THEN** the speed is 1 and a warning names the disagreement

#### Scenario: No match
- **WHEN** fewer than 3 coarse windows agree for every candidate
- **THEN** analysis fails with an error suggesting the files are not the same film

### Requirement: Exact speeds are preferred over fitted slopes

The system SHALL keep the exact candidate speed unless a free line fit implies more than 250 ms of
drift over the runtime and explains clearly more probes; then the speed is reported as measured
(non-exact).

#### Scenario: Edit steps do not change the speed
- **WHEN** the residual contains offset steps of tens of milliseconds
- **THEN** the speed stays exact and the steps become segments

### Requirement: Segments by penalised partition

The system SHALL keep only confident probes that at least 2 others within ±60 s confirm (15 ms),
weight each by its correlation, and split them into segments (an offset line each) minimising the
weighted squared residuals (noise scale at least 4 ms) plus a penalty per segment set by the
sensitivity (0 = one segment) and a penalty per drifting segment. A segment SHALL have at least the
minimum probes and length; neighbours whose lines stay within 12 ms SHALL be merged. Each boundary
SHALL be placed by comparing short-window correlation under both lines.

#### Scenario: Reel-change step
- **WHEN** the offset changes by 90 ms halfway through the film
- **THEN** two segments are reported with their offsets and a boundary between the neighbouring probes

#### Scenario: Stray probes
- **WHEN** two probes minutes apart agree on an offset 200 ms off and nothing near them confirms it
- **THEN** no segment is made for them

#### Scenario: Known edit steps
- **WHEN** Southpaw is analyzed with the defaults
- **THEN** its 7 segments are found, with the offsets in docs/testing.md within 1 ms

### Requirement: Drift inside segments

With drift `auto` a segment SHALL get a drift (offset change per second) when that pays for its
penalty, the segment spans at least 300 s with at least 12 probes, at least 2 in each third of it,
and the drift moves the offset at least 15 ms over it (at most 500 ppm); `off` never, `on` always (within those limits). Drifting segments SHALL be rendered by
fractional reads (windowed-sinc interpolation) and subtitles retimed along the same line.

#### Scenario: A step with few probes after it
- **WHEN** the offset steps +180 ms in the end credits and only three probes measure the new offset
- **THEN** the result is a step between the last probe of the old offset and the first of the new,
  not a drift

#### Scenario: Dub conformed at a slightly different rate
- **WHEN** the offset slides 60 ms over 20 minutes and snaps back at a reel change
- **THEN** one drifting segment covers the slide, not a staircase of steps

### Requirement: Segment settings without new probes

Sensitivity, drift, minimum probes and minimum length SHALL be settable globally and per donor (CLI
`--sensitivity [Dn=]X`, `--drift [Dn=]auto|off|on`, `--min-segment-probes`, `--min-segment-length`;
GUI and TUI), and changing them SHALL make the segments again from the existing probes (`resegment`,
envelopes from the cache). Probe confidence, spacing and window SHALL be settable too and need a new
analysis.

#### Scenario: Moving the slider
- **WHEN** the sensitivity of an analyzed donor is changed in the GUI
- **THEN** its segments are recomputed from the same probes and the timeline redraws without a new analysis

### Requirement: Side envelope for differing mixes

Tracks with two or more channels SHALL also yield a side envelope (left minus right, 20 ms log
energy) from the same decode pass, dropped when it is more than 30 dB below the mix. A fine probe
the mix cannot place near the line SHALL be measured on the side envelope (when both tracks have
one) and be confident there only with r >= 0.4 and peak ratio >= 1.3; each probe SHALL record its
feature (`mix` or `side`). The wide search SHALL use the mix only.

#### Scenario: Older German mix on a remixed disc
- **WHEN** the dub comes from a stereo stream of an older mix and the mix envelope places 229 of
  1369 probes
- **THEN** the side places about 200 more, on the same offset curve

#### Scenario: Matching mixes are unchanged
- **WHEN** the mix envelope places the probes (Southpaw, The Wild Robot)
- **THEN** the side adds no probe and the analysis is the same as without it

### Requirement: Scenes cut or added are found

Fine probes that cannot be placed within ±2 s of the coarse line SHALL be searched again within
±300 s and accepted only with r >= 0.35 and peak ratio >= 1.5.

#### Scenario: Donor lacks a scene
- **WHEN** 20 s are missing from the donor
- **THEN** the offset jumps forward by 20 s (/speed) and a `cut` gap of that length is reported

#### Scenario: Donor has an extra scene
- **WHEN** the donor carries 15 s the target lacks
- **THEN** the offset steps back by 15 s (/speed) at the insertion point and no gap is reported

### Requirement: False levels are pruned

A segment whose stretch correlates better (by 0.05) under a neighbouring segment's offset SHALL lose
its probes, and the partition SHALL run again.

#### Scenario: Repetitive credits music
- **WHEN** a few probes lock onto music one period off between two segments with the same offset
- **THEN** the result is one segment

### Requirement: Gaps are placed safely

A gap's start SHALL maximise clear evidence (r > 0.1) for the old offset before it and the new one
after; when positions tie, the gap SHALL cover the whole tie range, record the uncertainty and warn
when it exceeds 2 s. Lead and tail gaps SHALL cover target time before the donor's first and after
its last sample.

#### Scenario: Cut inside a dialogue scene
- **WHEN** the audio cannot place a 20 s cut closer than ±14 s
- **THEN** the gap spans the uncertain range and the warning names the spot

### Requirement: Cut scenes are placed by the picture

When target and donor have video, a cut gap placed with more than 0.05 s uncertainty SHALL be
searched again by matching normalised, letterbox-cropped thumbnails: the target before the gap
against the donor under the earlier offset, after it under the later one. When both sides match
(mean distance < 0.3) and the minimum is distinct, the gap SHALL be placed there to the frame;
otherwise the audio placement stays. Small edit steps SHALL NOT be snapped to the picture (J-cuts).

#### Scenario: Scene removed from the donor's video
- **WHEN** 20 s are removed from donor picture and sound inside a dialogue scene
- **THEN** the gap is placed within one frame of the true position

#### Scenario: Audio-only difference
- **WHEN** a release moves only the credits audio (Southpaw, +6.8 s) and the picture keeps matching
  the earlier offset
- **THEN** the picture check reports no cut and the audio placement stays

### Requirement: Steps are cut in quiet spots

The system SHALL move each step boundary (not gaps) to the quietest 300 ms of the dub track
(measured on both sides of the splice) within ±0.5 s of the located step, without crossing the
probes that measured either offset. Steps SHALL NOT be moved to picture cuts.

#### Scenario: Step inside dialogue
- **WHEN** the located step falls on speech and a pause lies within 3 s
- **THEN** the boundary moves into the pause

### Requirement: Audio-only donors

The system SHALL accept a donor without video (an audio file); speed candidates then come from the
known conversions only.

#### Scenario: Extracted dub track
- **WHEN** the donor is an `.m4a` holding the dub
- **THEN** the analysis gives the same result as for the release it came from

### Requirement: Analysis is read-only and machine-readable

`analyze` SHALL NOT write anything except the envelope cache, and SHALL print the full analysis and
the plan as JSON with `--json`.

#### Scenario: JSON output
- **WHEN** `driftless analyze --json TARGET DONOR` runs
- **THEN** stdout is one JSON object with `analysis` and `plan`
