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

### Requirement: Steps are cut in quiet spots

The system SHALL move each segment boundary to the quietest 300 ms of the dub track (measured on
both sides of the splice) within ±3 s of the located step, without crossing the probes that
measured either offset.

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
