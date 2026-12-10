# batch Specification

## Purpose
Run the mux for whole folders (seasons, collections) without pairing files by hand.

## Requirements

### Requirement: Pairing

`driftless batch TARGET_DIR DONOR_DIR...` SHALL pair each media file of the target folder with
exactly one file per donor folder by episode key (`S01E02`, `s1e2`, `1x02`), or without one by the
file name stripped of year, release and language tags. Targets with no or several matches SHALL be
reported as unpaired, not guessed.

#### Scenario: Season folders
- **WHEN** the target folder has `Show.S01E01.mkv` and `Show.S01E02.mkv` and the donor folder
  `show s01e02 GER.mp4`
- **THEN** S01E02 is paired and S01E01 is reported unpaired

### Requirement: Skips and dry run

A pair SHALL be skipped when the target already has every language that would be added, or when
its output exists (without `--force`). `--dry-run` SHALL only print the pairing and the planned
outputs.

#### Scenario: Already dubbed
- **WHEN** the target already has a German track and the donor's dub is German
- **THEN** the pair is skipped with that reason and nothing is analyzed

### Requirement: Summary and exit code

Every pair SHALL run like `mux` (analysis, render, verification, publish or discard) and failures
SHALL NOT stop the batch. The end SHALL be a summary table; the exit code SHALL be 2 if any pair
failed verification, 1 if any errored, else 0.

#### Scenario: One failure
- **WHEN** one of five pairs fails verification
- **THEN** the other four are processed and the exit code is 2
