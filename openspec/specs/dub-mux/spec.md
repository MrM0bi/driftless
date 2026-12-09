# dub-mux Specification

## Purpose
Add the donor track to a copy of the target, placed per the plan, without re-encoding the video.

## Requirements

### Requirement: Video and existing streams are copied untouched

The output SHALL contain every target stream except data streams and embedded cover images,
stream-copied (`mov_text` converted to SRT, disc PCM to FLAC), plus the new audio track as the last
audio track (language ISO 639-2/B, title).

#### Scenario: Muxing into Matroska
- **WHEN** `driftless mux TARGET DONOR` succeeds
- **THEN** the output is Matroska with the target's video stream unchanged and one more audio track

### Requirement: Codec choice

With `auto` the system SHALL stream-copy the donor track (timestamps shifted by the offset) when the
speed is 1, there is one segment, the offset is not negative and Matroska can hold the codec;
otherwise it SHALL re-encode to FLAC. `copy`, `flac`, `aac`, `ac3`, `eac3` and `opus` SHALL be
selectable; `copy` SHALL be refused when its conditions do not hold. Re-encoded tracks default to
48 kHz.

#### Scenario: Same speed, positive offset
- **WHEN** speed is 1, one segment, offset +15 ms, donor AAC
- **THEN** the AAC packets are copied unchanged

### Requirement: Track flags and manual nudge

`--default` SHALL make the new track the default audio track, clearing only the default flag of the
others. `--nudge-ms` SHALL shift every segment offset, and verification SHALL expect that shift.

#### Scenario: Nudge is not a verification failure
- **WHEN** the dub is muxed with `--nudge-ms 40`
- **THEN** verification measures against +40 ms and passes

### Requirement: Gaps are filled with the original audio

Unless `--no-fill` is given, every gap SHALL carry the target's reference track, downmixed to the
dub's layout, scaled by the measured dub/original level difference, with 10 ms crossfades; with
`--no-fill` gaps SHALL be silent.

#### Scenario: Donor starts later than the target
- **WHEN** the target has 11 s of studio logos before the donor's first sample
- **THEN** those 11 s of the new track carry the original audio

### Requirement: Placement is sample exact

The new track SHALL be rendered on the target timeline: donor audio decoded on its container
timeline, stretched with an exact integer-rate resample for rational speeds, and placed per segment
with 10 ms crossfades at segment changes; silence where the donor has no audio.

#### Scenario: Positive and negative offsets
- **WHEN** a segment offset is negative
- **THEN** the donor's leading audio is dropped rather than delayed

### Requirement: No unverified output is left behind

The mux SHALL write to a hidden `.<name>.partial.mkv` file and rename it to the output only after verification
passed; on failure it SHALL delete the partial file unless `--keep-failed` is given (then
`*.FAILED.mkv`), and SHALL exit with code 2.

#### Scenario: Verification fails
- **WHEN** verification fails without `--keep-failed`
- **THEN** no output file exists and the exit code is 2

### Requirement: Cancellation leaves nothing behind

Cancelling (Ctrl-C in the CLI, Esc in the TUI) SHALL stop ffmpeg and delete the partial file.

#### Scenario: Cancel during muxing
- **WHEN** the user cancels while the output is being written
- **THEN** no partial or output file remains and the CLI exits with 130

### Requirement: Existing outputs are not overwritten silently

The mux SHALL refuse to start when the output exists, unless `--force` is given, and SHALL refuse an
output path equal to an input.

#### Scenario: Output exists
- **WHEN** the output path exists and `--force` is absent
- **THEN** the command fails before decoding anything
