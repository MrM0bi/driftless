# dub-mux Specification

## Purpose
Add tracks from one or more donors to a copy of the target, each placed per its donor's plan,
without re-encoding the video.

## Requirements

### Requirement: Video and kept streams are copied untouched

The output SHALL contain the target's video, the kept target audio and subtitle tracks (default:
all), attachments and chapters, stream-copied (`mov_text` converted to SRT, disc PCM to FLAC; data
streams and embedded cover images dropped), then the added audio tracks after the kept audio and the
added subtitles after the kept subtitles, each with language (ISO 639-2/B) and title.

#### Scenario: Muxing into Matroska
- **WHEN** `driftless mux TARGET DONOR` succeeds
- **THEN** the output is Matroska with the target's video stream unchanged and one more audio track

### Requirement: One command

`driftless TARGET DONOR... [options]` (files and no subcommand) SHALL do what `driftless mux` does,
with every mux option; with one file or none the TUI SHALL start. The top-level help SHALL show
examples.

#### Scenario: Files without a subcommand
- **WHEN** the user runs `driftless film.mkv de.mp4 --codec eac3`
- **THEN** it analyzes, muxes with E-AC3 and verifies, exactly like `driftless mux film.mkv de.mp4 --codec eac3`

### Requirement: Several donors, chosen tracks, one output

Any number of donors SHALL be analyzed against the target separately and contribute to one output.
Per donor the user SHALL choose audio and subtitle tracks to add (default: the first audio language
the target lacks); per target the audio and subtitle tracks to keep. Each added track is rendered to
a hidden sidecar first; sidecars SHALL be removed in every case.

#### Scenario: Dub from one release, subtitles from another
- **WHEN** `driftless mux T D1 D2 --add D1:a0 --add D2:s0`
- **THEN** the output has the target's tracks, D1's audio placed by D1's map and D2's subtitles
  retimed by D2's map

### Requirement: Subtitles are retimed

Added subtitles SHALL be mapped onto the target timeline with their donor's speed and every edit
step (piecewise, `setts`), as text or image subtitles alike; events mapped before 0 are clamped.

#### Scenario: Known event times
- **WHEN** a donor subtitle event sits at donor time 4000 s and the plan maps it to target 4006.97 s
- **THEN** the output event starts at 4006.97 s

### Requirement: Muxer choice

`auto` SHALL use mkvmerge when it is installed (PATH, next to the executable, `DRIFTLESS_MKVMERGE`,
or MKVToolNix's default Windows folder) and the target is Matroska, else ffmpeg. Both muxers SHALL
produce the same track layout; mkvmerge warnings are reported, its errors fail the mux.

#### Scenario: Matroska target with MKVToolNix installed
- **WHEN** the target is .mkv and mkvmerge is found
- **THEN** the plan names mkvmerge and the output passes the same verification

### Requirement: Codec choice

With `auto` the system SHALL stream-copy the donor track (timestamps shifted by the offset) when the
speed is 1, there is one segment, the offset is not negative and Matroska can hold the codec;
otherwise it SHALL re-encode to FLAC, at 16 bit from a lossy donor codec and at 24 bit from a
lossless one (FLAC, TrueHD, DTS, PCM and the like). `copy`, `flac`, `aac`, `ac3`, `eac3` and `opus` SHALL be
selectable; `copy` SHALL be refused when its conditions do not hold. Re-encoded tracks default to
48 kHz. Every added audio track SHALL carry its expected rate (`est_bitrate`: lossy codecs their
bitrate, FLAC about 28 % of PCM at 16 bit and 46 % at 24 bit, copy the donor's stated rate), and the plan text SHALL show
the expected size over the film.

#### Scenario: Same speed, positive offset
- **WHEN** speed is 1, one segment, offset +15 ms, donor AAC
- **THEN** the AAC packets are copied unchanged

### Requirement: Track flags and manual nudge

`--default` SHALL make the first added (or a named) audio track the default, clearing only the
default flag of the others. `--nudge-ms` SHALL shift every segment offset of all or one donor, and
verification SHALL expect that shift.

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

### Requirement: Encoder priming is left to the player

The router SHALL write from target frame 0 and leave the encoder's signalled priming to the player.
Every decode (analysis, rendering, verification, previews from the start) SHALL trim the priming
when the installed ffmpeg keeps it, measured once per process, so the result does not depend on the
ffmpeg version.

#### Scenario: AAC dub with ffmpeg 8 and ffmpeg 9
- **WHEN** an AAC dub is muxed and verified with ffmpeg 9.1, and the file verified again with 8.0
- **THEN** both measure the same median (0.3 ms on Southpaw) and pass

### Requirement: No unverified output is left behind

The mux SHALL write to a hidden `.<name>.partial.mkv` file and rename it to the output only after verification
passed or was unverified (a track's sync not measurable); on failure it SHALL delete the partial
file unless keeping failed outputs is chosen (then `*.FAILED.mkv`), and SHALL exit with code 2.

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

### Requirement: Track names, clean-ups and muxer warnings

Kept target tracks SHALL be renamable (language, title) like added ones. Chapters and attachments
SHALL be removable on request. The muxer's warnings SHALL be collected and reported with the result;
ffmpeg's "forced the interleaving" warning SHALL trigger one re-mux with `-max_interleave_delta 0`
and "Too many packets buffered" one with `-max_muxing_queue_size 9999`, both reported as fixes.

#### Scenario: Forced interleaving
- **WHEN** ffmpeg warns that it forced the interleaving
- **THEN** the output is muxed again with `-max_interleave_delta 0` and the result names the fix

### Requirement: Track order

The output's audio tracks and its subtitle tracks SHALL each be orderable (`--order`, the TUI and
the GUI): the tracks given come first, in that order, the others follow in the default order (kept
target tracks, then the added ones by donor); video stays first. A track that is not in the output
SHALL be refused. Both muxers SHALL write the same order (ffmpeg by its map order, mkvmerge by
`--track-order`); default flags, renames, verification (tags, sync of each added track) and the
integrity check SHALL follow the tracks to their new positions, and the plan text SHALL list a
changed order.

#### Scenario: Dub first
- **WHEN** `driftless mux T D --add D1:a0 --order D1:a0`
- **THEN** the dub is the output's first audio track, the target's audio follows, and verification
  passes

### Requirement: Segment nudges

Besides a nudge for a whole donor, each of its plan segments SHALL take an extra nudge; verification
SHALL expect the combined offset per segment.

#### Scenario: One segment moved
- **WHEN** segment 3 of D1 gets +40 ms
- **THEN** only that stretch of the added track moves, and verification still passes
