# install-check Specification

## Purpose
Tell the user what driftless needs that is not installed, and where to get it, in every front end;
and ship what can be shipped (ffmpeg in the Windows release).

## Requirements

### Requirement: Tool lookup

ffmpeg, ffprobe and mkvmerge SHALL be found through `DRIFTLESS_FFMPEG` / `DRIFTLESS_FFPROBE` /
`DRIFTLESS_MKVMERGE`, then next to the executable, then in an `ffmpeg` folder next to it, then on
PATH (mkvmerge also in MKVToolNix's default Windows folder). A missing ffmpeg or ffprobe SHALL fail
with a message naming the download page and the variable.

#### Scenario: Windows release layout
- **WHEN** `driftless.exe` sits next to `ffmpeg\ffmpeg.exe` and `ffmpeg\ffprobe.exe` and PATH has
  neither
- **THEN** those copies are used

### Requirement: Installation check

`tools::check` SHALL report, per item, whether it is there, whether it is required, a detail (where,
version; or what does not work without it) and, when missing, a download link: ffmpeg (found and
runs; required), its FLAC encoder (required), its AAC/AC3/E-AC3/libopus encoders (optional, only for
`--codec`), its `setts` bitstream filter (optional: subtitle retiming), ffprobe (required), mkvmerge
(optional) and on Linux `xdg-open` (optional: "show in folder"). It SHALL end with an always-ok,
optional line for the envelope cache: its folder, size and file count, and the prune limits. The GUI
SHALL add an audio output device and, on Linux, the XDG desktop portal's file chooser (both
optional).

#### Scenario: No mkvmerge
- **WHEN** mkvmerge is not installed
- **THEN** the check lists it as optional and missing, says Matroska outputs are muxed by ffmpeg
  instead, and links to mkvtoolnix.download

#### Scenario: Cache size in doctor
- **WHEN** the user runs `driftless doctor` with 1.2 GB cached
- **THEN** a line `envelope cache: <folder>: 1.2 GB in N files (unused entries kept 7 days, at most
  2.0 GB)` is printed and does not affect the exit code

### Requirement: Shown in every front end

`driftless doctor` SHALL print the check (`--json`: the list) and exit 1 when something required is
missing; the MCP server SHALL offer it as the `doctor` tool. The GUI and the TUI SHALL run it in the
background at start, log every missing item and show each as a notice with its link (GUI: a strip
under the header; TUI: a card above the step panel). Optional notices SHALL be hideable, remembered
in the settings; required ones SHALL stay.

#### Scenario: Hiding an optional notice
- **WHEN** the TUI shows the mkvmerge notice and the user presses Enter on "Hide this notice"
- **THEN** the notice disappears and does not come back on the next start

### Requirement: ffmpeg in the Windows release

The Windows release archive SHALL contain ffmpeg.exe, ffprobe.exe and their DLLs in `ffmpeg/`, from
a pinned, checksum-verified LGPL build, with its license and a README naming the build, the FFmpeg
commit and where the source is. The release SHALL carry the FFmpeg source of that commit and the
build scripts as assets. The Linux archive SHALL not bundle ffmpeg.

#### Scenario: Release build
- **WHEN** `scripts/release-build.sh v2026-12.4` runs on the commit whose version is 2026-12.4
- **THEN** dist/ holds the Windows zip with `ffmpeg/`, the Linux tarball and the two source archives,
  and a checksum mismatch of the downloaded build stops the script
