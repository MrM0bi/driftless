# batch Specification

## Purpose
Run the mux for whole folders (seasons, collections) without pairing files by hand, from the CLI
(`driftless batch`) and as a queue in the GUI and the TUI (batch mode). One runner
(`driftless_core::batch::run_pair`) serves all three.

## Requirements

### Requirement: Pairing

`driftless batch TARGET_DIR DONOR_DIR...` SHALL pair each media file of the target folder with
exactly one file per donor folder. A target naming an episode SHALL pair by season and episode
(`S01E02`, `s1e2`, `S01.E02`, `1x02`), else by the episode number when one side names no season
(`E02`, `EP02`, `Episode 2`, `Folge 2`). Other targets SHALL pair by the file name stripped of year,
release and language tags, else by the most similar title when it shares at least half its words
and leads the next file by 0.15 (marked as a similar title). A donor file matched to several
targets SHALL stay with the strongest match. Earlier outputs (`<target stem>.<languages>.mkv`) SHALL
not be targets. Targets with no or several equal matches SHALL be reported as unpaired, not guessed.

#### Scenario: Season folders
- **WHEN** the target folder has `Show.S01E01.mkv` and `Show.S01E02.mkv` and the donor folder
  `show s01e02 GER.mp4`
- **THEN** S01E02 is paired and S01E01 is reported unpaired

#### Scenario: Different naming schemes
- **WHEN** the targets are `Show.S01E14.2160p.mkv` and `The.Wild.Robot.2024.2160p.mkv` and the
  donors `Die Serie - Folge 14.mp4` and `Wild Robot German.mp4`
- **THEN** episode 14 pairs by its number and the film by its similar title

### Requirement: Skips and dry run

A pair SHALL be skipped when the target already has every language that would be added, or when
its output exists (without `--force`). A language given for the added track (`--lang`, or the donor
folder's language in batch mode) SHALL count as the language that would be added, for the skip and
for the output name. `--dry-run` SHALL only print the pairing and the planned outputs.

#### Scenario: Already dubbed
- **WHEN** the target already has a German track and the donor's dub is German
- **THEN** the pair is skipped with that reason and nothing is analyzed

#### Scenario: Untagged dub named by hand
- **WHEN** the donor's dub has no language tag and the user gives `ger` for it
- **THEN** the output is named `<target>.ger.mkv` and its added track is tagged German

### Requirement: Summary and exit code

Every pair SHALL run like `mux` (analysis, render, verification, publish or discard) and failures
SHALL NOT stop the batch. The end SHALL be a summary table; the exit code SHALL be 2 if any pair
failed verification, else 1 if any errored, else 3 if any is UNVERIFIED, else 0.

#### Scenario: One failure
- **WHEN** one of five pairs fails verification
- **THEN** the other four are processed and the exit code is 2

### Requirement: Folder queue in the GUI and TUI

The GUI and the TUI SHALL offer a batch mode next to the single-film steps (the Single / Batch switch
in the header; TUI: also F7; folders as TUI arguments start in it). Before a target folder is
chosen, batch mode SHALL show the folder layout it expects as a small file tree and offer to create
it (`Targets/`, `Donors/` and `Output/` in a chosen folder, the output folder then chosen). The
output folder SHALL be visible at all times, and each row SHALL say where its file goes or went. The user chooses a target folder, one or more donor
folders and optionally an output folder; the pairing SHALL appear at once as a queue (pairs in name
order, then the unpaired targets with the reason), each donor with how it was matched. Every row's
donor files SHALL be choosable by hand from the donor folder's files, or the target left out.
Running the queue SHALL treat every pair like `driftless batch` with the automatic dub, every target
track kept, and the audio format, muxer, gap filling, threshold and keeping failed outputs set in the panel (`copy` is not
offered; automatic copies where it can); existing outputs are skipped. Each donor folder SHALL offer
a language and a title for the dub it adds to every pair (default: automatic, the track's own, else
guessed from the file name, like `--lang` / `--title` on `driftless batch`). Each row SHALL show waiting,
running (with stage and progress), PASS, UNVERIFIED, FAIL, error, skipped or unpaired, with the medians, the
reason or the error. A muxed pair SHALL offer a drift graph per donor: the analysis' deviations
from one offset and its levels, and the verification's deviations after the mux. Cancel SHALL stop the queue after the running pair (its partial output removed,
the pair waiting again); a failure SHALL NOT stop it. "Pair again" reads the folders anew.

#### Scenario: Season in the GUI
- **WHEN** the target folder holds Southpaw_EN.mp4, The Wild Robot (output already there) and
  TESTING.mkv, the donor folder Southpaw_DE.mp4 and The Wild Robot_DE.mp4
- **THEN** the queue shows two pairs and TESTING.mkv unpaired; running it writes Southpaw with PASS
  and skips The Wild Robot because its output exists
