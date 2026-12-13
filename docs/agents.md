# AI agents (MCP)

`driftless mcp` is a [Model Context Protocol](https://modelcontextprotocol.io) server on stdin/stdout,
so AI agents (Claude Code, Claude Desktop, any MCP client) can find, probe, analyze, mux and verify
films. It runs the CLI's own commands in-process: the options and the text the agent reads are the
CLI's.

## Setup

```bash
claude mcp add driftless -- driftless mcp            # Claude Code (path to the exe if not on PATH)
```

Other clients (Claude Desktop `claude_desktop_config.json` and similar):

```json
{ "mcpServers": { "driftless": { "command": "C:\\Tools\\driftless.exe", "args": ["mcp"] } } }
```

ffmpeg/ffprobe are found as for the CLI (`DRIFTLESS_FFMPEG`, next to the executable or in its
`ffmpeg` folder, PATH); set `env` in the client's config when the agent's environment lacks them.
The `doctor` tool says what is missing.

## Tools

| Tool | Kind | What |
|------|------|------|
| `doctor` | instant | is ffmpeg/ffprobe (with the needed encoders) and mkvmerge installed; download links for what is missing; the envelope cache's size |
| `find_media {dir}` | instant | media files in a folder, with sizes |
| `probe {path}` | instant | tracks (codec, channels, language, title, default, bitrate), duration |
| `analyze {target, donors, json?, options?}` | job | speed, offset curve, segments, gaps, warnings, plan with codecs and sizes; writes nothing |
| `mux {target, donors, options?}` | job | analyze, write, verify; PASS keeps the file, FAIL deletes it |
| `verify {output, target, options?}` | job | re-measure an already muxed file |
| `batch {targets, donor_dirs, options?}` | job | pair folders by S01E02 or title, mux each (`dry_run` first) |
| `job_status {job_id, wait_seconds?, full_output?}` | instant | running: stage, percent, recent info; finished: output text, exit code, mux verification |
| `job_cancel {job_id}` | instant | stop cleanly (ffmpeg stopped, partial files deleted) |
| `job_list` | instant | every job of the session |

`options` are the CLI flags without dashes, underscores for hyphens: `{"codec": "eac3", "add":
["D1:a0", "D1:s2"], "lang": ["D1:a0=ger"], "default": true, "output": "/films/x.mkv", "force": true}`
(see [cli.md](cli.md)). They go through the CLI's parser, so a bad value comes back as the same error
the CLI prints, before any job starts.

Jobs take minutes (analysis 1-3 per donor, a mux 5-10): the agent calls `job_status` with
`wait_seconds` up to 60 until the status is `done`, `failed` or `cancelled`. Exit codes as in the CLI:
0 success, 2 verification failed, 1 error, 130 cancelled. When the client disconnects, running jobs
are cancelled and clean up.

## Notes for agents

- Use absolute paths. Outputs are about as large as the target (8-16 GB).
- `mux` refuses an existing output; pass `force` only with the user's consent.
- Read the analysis before muxing: warnings (low confidence, cut scenes placed by the picture, short
  segments) are spots a human should listen to; `nudge_ms` / `segment_nudge_ms` shift the dub.
- The protocol channel is stdout: nothing else may write there (children's stdout is captured or
  discarded; progress goes into the job, not stderr).
