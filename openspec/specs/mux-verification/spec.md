# mux-verification Specification

## Purpose
Prove the output is in sync by re-measuring it, independently of how it was produced.

## Requirements

### Requirement: Sync is re-measured over the whole runtime

Verification SHALL decode the output's new track on its container timeline and probe it against
the target's reference track every 10 s, on the mix and side envelopes like the analysis. A track
is measurable when at least 20 probes are confident and they lie in at least 75 % of the film's
10-minute stretches; it passes when, in addition,
at least 90 % of confident probes are within the threshold (default 40 ms) and their median is within
half the threshold.

#### Scenario: Lost delay is caught
- **WHEN** the muxed track lost its start delay
- **THEN** the probes show the delay as residual and verification fails

### Requirement: Unmeasurable sync is unverified, not failed

The verdict SHALL be `pass` when every check passes and every added track passes, `fail` when a
check fails or a measurable track is out of sync, and otherwise `unverified` (a track is not
measurable). An unverified output SHALL be kept under its name with a warning to check it by ear;
`mux` and `verify` SHALL exit 3. A failed output SHALL be deleted unless keeping failed outputs is
chosen (`--keep-failed`, the GUI's and TUI's setting), which renames it to `*.FAILED.mkv`.

#### Scenario: Releases with different mixes
- **WHEN** confident probes lie in only a third of the film's 10-minute stretches and every container
  check passes
- **THEN** the verdict is unverified, the output is written and the exit code is 3

#### Scenario: Few but spread probes
- **WHEN** 15 % of the probes are confident, in every 10-minute stretch, and 95 % of them within 40 ms
- **THEN** the track is measured and passes

### Requirement: Container layout is checked

Verification SHALL check the audio and subtitle track counts against the plan, that the video
stream matches the target's (codec, size, frame rate), every added track's language tag, that the
duration is within 2 s, and the interleaving: packets of added audio within 2 s of the video packets
around them in the file (read in four short windows). Every added audio track SHALL be re-measured
on its own; the output passes only if all pass.

#### Scenario: Language normalisation
- **WHEN** the plan says `de` and the container stores `ger`
- **THEN** the language check passes

#### Scenario: Interleaving
- **WHEN** an added track's packets were written far from their video in the file
- **THEN** the interleaving check fails and names the distance

### Requirement: Optional integrity proof

With `--integrity` verification SHALL compare packet hashes of every copied stream of the target
with the output's (skipping streams the mux converts) and fail on any difference.

#### Scenario: Remux from MP4 to Matroska
- **WHEN** a HEVC/E-AC3 MP4 target is muxed with `--integrity`
- **THEN** the integrity check reports the copied streams bit-identical

### Requirement: Existing files can be verified

`driftless verify OUTPUT --target TARGET` SHALL run the same checks on any muxed file (default: its
last audio track) and exit 0 on pass, 3 when unverified, 2 on fail.

#### Scenario: Checking a third-party mux
- **WHEN** verify runs on another tool's output
- **THEN** it reports the residual statistics and the worst probes
