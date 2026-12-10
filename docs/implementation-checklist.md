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

A release is a tag on `main` matching the workspace version: bump `version` in `Cargo.toml`, merge,
then `git tag v0.2.0 && git push origin v0.2.0`. Woodpecker runs the checks, builds
`driftless-<tag>-windows-x86_64.zip` and `driftless-<tag>-linux-x86_64.tar.gz`
(`scripts/release-build.sh`) and attaches them to a GitHub release with generated notes
(`scripts/release-publish.sh`, repository secret `github_token` with contents: write).
