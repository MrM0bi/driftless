# mcp Specification

## Purpose
Let AI agents use driftless through the Model Context Protocol: find and probe files, analyze, mux,
verify and batch, with long operations as jobs.

## Requirements

### Requirement: Stdio server

`driftless mcp` SHALL speak MCP (JSON-RPC 2.0, one message per line) on stdin/stdout: `initialize`
(answering the client's protocol version when supported, with instructions for agents), `ping`,
`tools/list` and `tools/call`; notifications get no answer, unknown methods error -32601. Nothing
else SHALL be written to stdout. When stdin ends, running jobs SHALL be cancelled and awaited.

#### Scenario: Handshake
- **WHEN** a client sends `initialize` with protocol version 2025-03-26
- **THEN** the answer carries 2025-03-26, the tools capability and the server's name and version

### Requirement: Tools are the CLI's commands

`doctor`, `find_media` and `probe` SHALL answer directly (`doctor`: the installation check). `analyze`, `mux`, `verify` and `batch` SHALL map their
arguments to the CLI's command line (`options` keys are flags without dashes; true = switch, lists =
repeated flags), parse it with the CLI's parser and fail as a tool error, without a job, when it does
not parse. Otherwise they SHALL start a job running the same command in-process and return its id.

#### Scenario: Bad codec
- **WHEN** `mux` is called with `options: {codec: "mp9"}`
- **THEN** the call is a tool error naming the bad value and no job starts

### Requirement: Jobs

`job_status` SHALL report a running job's stage, percent and recent info, optionally waiting up to 60 s
for it to end, and a finished job's output text, exit code (CLI meaning) and, for mux, the
verification. `job_cancel` SHALL stop a job the way Ctrl-C stops the CLI (partial files deleted).
`job_list` SHALL list the session's jobs.

#### Scenario: Cancelled mux
- **WHEN** a running mux job is cancelled
- **THEN** its status becomes cancelled (exit code 130) and no partial output or sidecar remains
