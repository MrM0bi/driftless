# driftless

Add the dub from one release of a film (the *donor*) to a better release (the *target*), in sync,
without re-encoding the video, and verify the result automatically. Rust workspace: `driftless-core`
(library), `driftless-cli` (clap CLI + ratatui TUI in `src/tui/`), `driftless-gui` (egui/eframe,
Windows and Linux).

## Rules

- **Every change follows `docs/implementation-checklist.md`** (explore, propose, implement, close;
  release only on explicit request). `openspec/changes/` is gitignored working notes.
- **Keep this file small.** Change it only when a rule, command, pitfall or pointer row changes.
  Every fact has one home: detail in `docs/`, behaviour truth in `openspec/specs/` and the source.
- **The repo is public.** Never commit media, secrets, personal paths or email addresses. Test media
  lives outside the repo (`docs/testing.md`); outputs are 8-16 GB, write them outside it too.
- **Clean up branches and worktrees.** Once a branch is merged or abandoned, delete it locally and on
  the remote, remove its worktree (`git worktree remove`, then `git worktree prune`) and prune stale
  remote refs (`git fetch --prune`). Never remove a worktree with uncommitted work or one another
  session is using; ask instead.

## Architecture

```
per donor: probe (ffprobe) ─► decode envelopes (ffmpeg pipe, 8 kHz mono, cached) ─► coarse search per
   speed candidate ─► fine probes ─► robust fit + edit-step segments (+ cut scenes placed by the picture)
─► Plan (kept target tracks + per donor: map and added tracks) ─► one sidecar per added track
   (ffmpeg ◄─► Rust router ◄─► ffmpeg; copy; retimed subtitles) ─► mux (ffmpeg -copyts or mkvmerge)
─► verify (counts, tags, interleaving, re-measure every added audio track) ─► pass: rename / fail: delete
```

- Model: `target_time = donor_time / speed + offset(segment)`. Speeds are exact rationals when they
  match a known film/video conversion.
- ffmpeg/ffprobe/mkvmerge are **subprocesses only**, never linked. Build commands via
  `Tools::ffmpeg()` / `ffprobe()` / `tools::command` (no console flashes under the Windows GUI). A
  new external dependency gets a check in `tools::check` (`driftless doctor`). Lookup order: README.
- The core is UI-agnostic: progress and cancellation go through the `Progress` trait, nothing in the
  core prints, every result type is `Serialize` (`--json` / `--report` are the machine interface;
  tests assert on it).
- Shared, so wording and cleanup rules live once: `Plan::build`, `pipeline::mux_and_verify`,
  `report` (text summaries), `session` (GUI + TUI model), `batch::run_pair` (CLI `batch` and both
  queues).

## Pitfalls (hard-won)

- **Decode with `decode::lead_filter`** (`aresample=async=1:first_pts=0`, plus the priming trim),
  always (analysis, rendering, verification). Without it a delayed track decodes from its first
  packet and the delay silently disappears.
- **Frame rates lie.** A donor flagged 24 fps can run at the 23.976 target's speed (The Wild Robot
  DE). Candidates come from the fps pair, the decision from the measurement.
- **Exact speed beats a fitted slope.** Edit steps tilt a free fit to a bogus speed (1.000991 instead
  of 1001/1000); a slope is accepted only for drift beyond 250 ms over the runtime.
- **Language codes:** Matroska stores ISO 639-2/B (`ger`, not `deu`). Compare via `lang::normalize`.
- **`atempo`/`adelay` into an encoder** gave `Non-monotonic DTS`; rendering runs through the Rust
  router (sample-exact placement) and exact-rate `aresample/asetrate` stretching.
- **Encoder priming depends on the ffmpeg version**: ffmpeg 9 drops the priming Matroska signals
  (AAC 1024, AC3/E-AC3 256, Opus 312 samples), ffmpeg 8 keeps it. Files leave it to the player; every
  decode starts with `decode::lead_filter`, which trims it where ffmpeg keeps it. Re-measure with
  both versions when adding a codec.
- **Donor audio longer than the target**: the router stops at the target's end and kills the
  decoder; its broken-pipe exit is expected.
- **ffmpeg shifts every input to start at 0** unless `-copyts`; the final mux needs it (sidecars carry
  target-timeline timestamps). Escape commas in `setts` expressions (`\,`).
- **Picture lag between releases**: container delays move a picture a frame or two against its
  sound; picture matching measures that lag before comparing frames (`video.rs`).

## Build & test

```bash
cargo build && cargo test
cargo clippy --all-targets -- -D warnings && cargo fmt --check
cargo run -p driftless-cli -- doctor                    # installed tools, links for missing ones
cargo run -p driftless-cli -- analyze TARGET DONOR      # read-only
cargo test -p driftless-cli --test media -- --ignored   # real-media regression (skips if absent)
scripts/media-test.sh                                   # full mux + verify on both test sets
scripts/windows-build.sh                                # Windows .exe files from Linux (zig)
```

Linux GUI builds need `libasound2-dev`. CI is Woodpecker (`.woodpecker.yaml`, comments explain each
step); keep all cargo work in one step, parallel steps sharing `CARGO_HOME` stall.

## Where detail lives

| Topic | Source |
|-------|--------|
| Install, runtime dependencies, tool lookup | `README.md` |
| Algorithm: features, search, fit, segments, rendering, verification | `docs/algorithm.md` |
| CLI commands, options, exit codes, report JSON | `docs/cli.md` (+ `driftless --help`) |
| MCP server for AI agents (`driftless mcp`) | `docs/agents.md` |
| Test media, expected results, regression tests | `docs/testing.md` |
| Change workflow, versions, releases | `docs/implementation-checklist.md` |
| GUI visual decisions / product context | `DESIGN.md` / `PRODUCT.md` |
| Roadmap and open ideas | `docs/roadmap.md` |
| Behaviour specs | `openspec/specs/<capability>/spec.md` |
