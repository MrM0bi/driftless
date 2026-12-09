# dub-mux Specification

## Purpose
Add the donor track to a copy of the target, placed per the plan, without re-encoding the video.

## Requirements

### Requirement: Video and existing streams are copied untouched

The output SHALL contain every target stream except data streams, stream-copied, plus the new audio
track as the last audio track (FLAC, language ISO 639-2/B, title, not default).

#### Scenario: Muxing into Matroska
- **WHEN** `driftless mux TARGET DONOR` succeeds
- **THEN** the output is Matroska with the target's video stream unchanged and one more audio track

### Requirement: Placement is sample exact

The new track SHALL be rendered on the target timeline: donor audio decoded on its container
timeline, stretched with an exact integer-rate resample for rational speeds, and placed per segment
with 10 ms crossfades at segment changes; silence where the donor has no audio.

#### Scenario: Positive and negative offsets
- **WHEN** a segment offset is negative
- **THEN** the donor's leading audio is dropped rather than delayed

### Requirement: No unverified output is left behind

The mux SHALL write to a `.partial.mkv` file and rename it to the output only after verification
passed; on failure it SHALL delete the partial file unless `--keep-failed` is given (then
`*.FAILED.mkv`), and SHALL exit with code 2.

#### Scenario: Verification fails
- **WHEN** verification fails without `--keep-failed`
- **THEN** no output file exists and the exit code is 2

### Requirement: Existing outputs are not overwritten silently

The mux SHALL refuse to start when the output exists, unless `--force` is given.

#### Scenario: Output exists
- **WHEN** the output path exists and `--force` is absent
- **THEN** the command fails before decoding anything
