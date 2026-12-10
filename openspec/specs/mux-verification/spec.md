# mux-verification Specification

## Purpose
Prove the output is in sync by re-measuring it, independently of how it was produced.

## Requirements

### Requirement: Sync is re-measured over the whole runtime

Verification SHALL decode the output's new track on its container timeline and probe it against
the target's reference track every 10 s, and SHALL pass only when at least 20 probes (and 25 % of
all) are confident, at least 90 % of confident probes are within the threshold (default 40 ms) and
their median is within half the threshold.

#### Scenario: Lost delay is caught
- **WHEN** the muxed track lost its start delay
- **THEN** the probes show the delay as residual and verification fails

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
last audio track) and exit 0 on pass, 2 on fail.

#### Scenario: Checking a third-party mux
- **WHEN** verify runs on another tool's output
- **THEN** it reports the residual statistics and the worst probes
