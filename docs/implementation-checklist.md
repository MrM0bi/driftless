# Implementation checklist

Every change (feature, fix, refactor) runs through these phases. OpenSpec drives explore, propose
and apply; `openspec/changes/` is gitignored, `openspec/specs/` is the committed behaviour truth.

| Phase | When | Gate |
|-------|------|------|
| 1. Explore | behaviour unclear (new media quirk, new tool flag) | verified on real media, not assumed |
| 2. Propose | before code (`/opsx:propose`) | decisions settled with the user where they are theirs |
| 3. Implement | while working through `tasks.md` | tests and clippy clean |
| 4. Close | always | specs, docs and AGENTS.md match the code |
| 5. Release | **only on explicit request** | nothing auto-merged or auto-tagged |

## 1. Explore

- Measure before designing: run `driftless analyze --json` on the test sets and look at the probes.
- New media behaviour that outlives the change goes to `docs/algorithm.md` (or Pitfalls in AGENTS.md
  if it is a trap).

## 3. Implement

- Core logic in `driftless-core`, UI only in the front ends. New result data is `Serialize`.
- Long-running work reports through `Progress`; nothing in the core prints.
- Unit tests next to the code (synthetic signals, no media). Real-media assertions go to
  `crates/driftless-cli/tests/media.rs` (ignored by default, skip when media is absent).
- External tools: subprocess only; check the command works with the ffmpeg on Windows too
  (no shell syntax, no `/dev/*` paths, `pipe:` I/O only).
- `cargo fmt`, `cargo clippy --all-targets -- -D warnings`, `cargo test` green.

## 4. Close

- Delta specs synced to `openspec/specs/`.
- `docs/` updated (CLI options in `docs/cli.md`, algorithm changes in `docs/algorithm.md`).
- If the change alters behaviour on the test sets: rerun `scripts/media-test.sh` and update the
  expected results in `docs/testing.md`.
- AGENTS.md only if a rule, command, pitfall or pointer row changed.

## 5. Release (explicit request only)

Conventional-commit PR titles (`feat`, `fix`, `docs`, `refactor`, `test`, `chore`, `ci`, `perf`);
squash merge.

**Version:** `YYYY-MM.N`, derived from git at build time (`crates/driftless-core/build.rs`): the
commit's month (UTC) and its number among that month's commits on main (each squash merge counts
one). Nothing is bumped or committed for it; `driftless --version` and the GUI's title show it.
`DRIFTLESS_VERSION` overrides it.

**A release** marks one version, and only on the user's explicit request: tag the merge commit with
its version, `git tag v2026-12.4 <commit> && git push origin v2026-12.4` (the build refuses a tag
that is not that commit's version). Only then does Woodpecker build the CLI and the GUI for Linux and
Windows (`scripts/release-build.sh`): `driftless-<version>-windows-x86_64.zip` (with ffmpeg and
ffprobe in `ffmpeg/`: the newest ffmpeg release line from FFmpeg-Builds' newest month-end LGPL
autobuild, checked against GitHub's SHA-256, plus its license) and
`driftless-<version>-linux-x86_64.tar.gz`, fetch the bundled ffmpeg's source and build scripts as two
more assets (LGPL: the source ships with the
binaries) and attaches everything to a GitHub release with generated notes
(`scripts/release-publish.sh`, repository secret `GITHUB_ACCESS_TOKEN` with contents: write). Each
release takes the newest ffmpeg on its own (the build log names it); `FF_AUTOBUILD=autobuild-...`
pins another one. When a new ffmpeg major version arrives, check `driftless doctor` and a mux with it
on Windows (encoder priming, AGENTS.md Pitfalls).
