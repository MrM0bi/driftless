# envelope-cache Specification

## Purpose
Keep decoded analysis envelopes between runs so re-analysis, re-segmenting, timeline levels and
verification do not decode again, without letting the cache grow without bound.

## Requirements

### Requirement: Cache location and keys

Decoded analysis envelopes SHALL be cached in `<platform cache dir>/driftless/cache` as
`env-<key>.f32` (and `side-<key>.f32` for tracks with two or more channels; empty when the track
has no usable side), the key hashing the file's absolute path, size, modification time, the track,
the trimmed priming and the envelope version. `--no-cache` SHALL neither read nor write it. Reading
an entry SHALL set its files' modification time to now, so the time records the last use.

#### Scenario: Re-run on the same files
- **WHEN** a pair is analysed twice
- **THEN** the second run decodes nothing and logs "using cached envelope"

### Requirement: Automatic prune

A prune SHALL delete every cache entry unused for more than 7 days, then the least recently used
entries until the cache holds at most 2 GB, and every envelope file (`env-*.f32`, `side-*.f32`,
`*.tmp`) left directly in `<platform cache dir>/driftless` by older versions. An entry's `env` and
`side` files SHALL go together. It SHALL run when the GUI or the TUI starts, after each mux or batch
job they run, and at the end of every CLI command that used the cache (also when the MCP server
runs it). A file that cannot be deleted
(in use) SHALL be skipped silently; a prune never fails a command.

#### Scenario: Old entries go
- **WHEN** the GUI starts and an entry was last used 8 days ago
- **THEN** its files are deleted

#### Scenario: Size cap
- **WHEN** a batch leaves 2.4 GB of entries, all used today
- **THEN** the oldest-used entries are deleted until at most 2 GB remain, and the current job's
  entries (used last) stay

### Requirement: Clearing the cache

`driftless cache clear` SHALL delete every cache entry and print how many files and bytes it
removed (`--json`: `{ "files": N, "bytes": B }`), exit 0. A missing cache folder SHALL count as
empty.

#### Scenario: Clear
- **WHEN** the user runs `driftless cache clear` with 40 entries cached
- **THEN** the cache folder holds no envelope files and the output names the freed size
