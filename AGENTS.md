# driftless

**Project:** add the dub from one release of a film (the *donor*) to a better release (the *target*),
in sync, without re-encoding the video, and verify the result automatically. Rust workspace:
`driftless-core` (library), `driftless-cli` (clap CLI + ratatui TUI in `src/tui/`), `driftless-gui`
(egui/eframe desktop GUI, Windows and Linux).

**Keep docs current, but keep this file small.** Update it only when a rule, command, pitfall or
pointer-table row changes. Detail lives in `docs/` (Tier 1) and `openspec/specs/` (behaviour truth,
Tier 2 together with the source). Every fact has one home.

**Every change follows `docs/implementation-checklist.md`** (explore, propose, implement, close;
release only on explicit request). OpenSpec `openspec/changes/` is gitignored working notes.

**Never commit media.** Test sets live outside the repo (`docs/testing.md`); `.gitignore` blocks
common media extensions. Generated outputs are 8-16 GB; write them outside the repo.

## Architecture

```
per donor: probe (ffprobe) ─► decode envelopes (ffmpeg pipe, 8 kHz mono, cached) ─► coarse search per
   speed candidate ─► fine probes ─► robust fit + edit-step segments (+ cut scenes placed by the picture)
─► Plan (kept target tracks + per donor: map and added tracks) ─► one sidecar per added track
   (ffmpeg ◄─► Rust router ◄─► ffmpeg; copy; retimed subtitles) ─► mux (ffmpeg -copyts or mkvmerge)
─► verify (counts, tags, interleaving, re-measure every added audio track) ─► pass: rename / fail: delete
```

- ffmpeg/ffprobe (and optional mkvmerge) are **subprocesses only** (no linking; keeps Windows builds
  trivial; the Windows release bundles an LGPL ffmpeg in `ffmpeg/`). Lookup: `DRIFTLESS_FFMPEG` /
  `_FFPROBE` / `_MKVMERGE`, next to the executable or in its `ffmpeg` folder, then PATH (mkvmerge also
  MKVToolNix's Windows folder). `tools::check` (`driftless doctor`, notices in GUI/TUI) says what is
  missing, with download links; a new external dependency gets a check there. Build commands via `Tools::ffmpeg()` / `ffprobe()` /
  `tools::command` (no console window flashes under the Windows GUI).
- The core is UI-agnostic: progress (stages, fractions, live probes) and cancellation go through the
  `Progress` trait; every result type is `Serialize` (the CLI's `--json` and `--report` are the machine
  interface; tests assert on it). `Plan::build`, `pipeline::mux_and_verify` and the text summaries
  (`report`) are shared by all front ends, so cleanup rules and wording live in one place; the GUI
  and the TUI share their model too (`session`: files, ticks, jobs, spots to check, drift data, the
  folder queue); `batch::run_pair` runs one pair for the CLI's `batch` and both queues.
- Model: `target_time = donor_time / speed + offset(segment)`. Speeds are exact rationals when they
  match a known film/video conversion.

## Pitfalls (hard-won)

- **Decode with `aresample=async=1:first_pts=0`**, always, for analysis, rendering and verification.
  Without it a delayed track decodes from its first packet and the delay silently disappears.
- **Frame rates lie.** The Wild Robot DE donor is flagged 24 fps but its audio runs at the 23.976
  target's speed. Candidates come from the fps pair, the decision comes from the measurement.
- **Exact speed beats a fitted slope.** Edit steps tilt a free line fit to a bogus speed (1.000991
  instead of 1001/1000); a slope is accepted only for drift beyond 250 ms over the runtime.
- **Language codes:** Matroska stores ISO 639-2/B (`ger`, not `deu`). Compare via `lang::normalize`.
- **`atempo`/`adelay` into an encoder** gave `Non-monotonic DTS`; rendering therefore runs through the
  Rust router (sample-exact placement) and exact-rate `aresample/asetrate` stretching.
- **Encoder priming is not removed on playback from Matroska** (AAC 1024, AC3/E-AC3 256, Opus 312
  samples): the router starts that many frames early (`mux::encoder_delay`). Verification caught the
  21 ms AAC shift; re-measure when adding a codec.
- **Donor audio longer than the target**: the router stops at the target's end and kills the decoder;
  its broken-pipe exit is expected, not an error.
- **ffmpeg shifts every input to start at 0** unless `-copyts`: the final mux needs it, because the
  sidecars already carry target-timeline timestamps (a copied track starting at +11 s, subtitles at
  their first event). `setts` expressions need their commas escaped (`\,`), or ffmpeg splits the
  filter list.
- **Picture lag between releases**: container delays move a release's picture a frame or two against
  its sound; picture matching measures that lag before comparing frames (`video.rs`).

## Build & test

```bash
cargo build                    # dev build (dependencies at opt-level 3, analysis stays fast)
cargo test                     # unit tests
cargo clippy --all-targets -- -D warnings && cargo fmt --check
cargo run -p driftless-cli -- doctor                    # what is installed, links for what is missing
cargo run -p driftless-cli -- analyze TARGET DONOR      # read-only
cargo test -p driftless-cli --test media -- --ignored   # real-media regression (skips if absent)
scripts/media-test.sh          # full mux + verify on both test sets
scripts/windows-build.sh       # Windows .exe files from Linux (cargo-zigbuild + zig)
```

The GUI's player uses cpal (ALSA on Linux): Linux builds need `libasound2-dev` (or `PKG_CONFIG_PATH` to
an `alsa.pc` for the installed `libasound.so.2`). GUI visual decisions: `DESIGN.md`; product context:
`PRODUCT.md`.

CI (Woodpecker, `.woodpecker.yaml`): fmt, then one `check` step (clippy, tests, Windows clippy for
`x86_64-pc-windows-gnu`, sequential in one container; skipped for docs-only PRs), the conventional PR
title; release tags also build and publish the archives. Cargo work stays in one step: parallel steps
sharing `CARGO_HOME` stalled for an hour. Images, zig and cargo-zigbuild are pinned (digest, sha256,
version).

## Where detail lives

| Topic | Source |
|-------|--------|
| Algorithm: features, search, fit, segments, rendering, verification | `docs/algorithm.md` |
| CLI commands, options, exit codes, report JSON | `docs/cli.md` (+ `driftless --help`) |
| MCP server for AI agents (`driftless mcp`): tools, jobs, setup | `docs/agents.md` |
| Test media, expected results, regression tests | `docs/testing.md` |
| Roadmap and open ideas | `docs/roadmap.md` |
| Change workflow | `docs/implementation-checklist.md` |
| Behaviour specs | `openspec/specs/<capability>/spec.md` |
