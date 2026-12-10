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

### Requirement: Edit steps become segments

The system SHALL split the confident fine-probe residuals into constant-offset segments when at
least 2 consecutive probes agree within 8 ms and differ by more than 15 ms from the current level,
and SHALL place each boundary by comparing short-window correlation under both offsets.

#### Scenario: Reel-change step
- **WHEN** the offset changes by 90 ms halfway through the film
- **THEN** two segments are reported with their offsets and a boundary between the neighbouring probes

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

A level whose stretch correlates better (by 0.05) under a neighbouring level's offset SHALL be
merged into that neighbour.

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
