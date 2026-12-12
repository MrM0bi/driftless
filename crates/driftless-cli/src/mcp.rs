//! `driftless mcp`: a Model Context Protocol server on stdin/stdout, so AI agents can use driftless.
//!
//! JSON-RPC 2.0, one message per line (the MCP stdio transport). Quick tools (`probe`,
//! `find_media`) answer directly. `analyze`, `mux`, `verify` and `batch` take minutes, so they start a
//! job and return its id; `job_status` reports progress (and can wait for the end), `job_cancel`
//! stops one cleanly. Jobs run the CLI's own commands in-process: options are the CLI's flags
//! (`codec: "eac3"` = `--codec eac3`), parsed by the same parser, with the same text as the result.
//! Nothing but protocol messages may reach stdout; children's stdout is captured or discarded.

use crate::{Cli, Out};
use anyhow::{Context, Result, bail};
use clap::Parser;
use driftless_core::{Event, Progress, Tools, probe};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::io::{BufRead, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const PROTOCOLS: &[&str] = &["2025-06-18", "2025-03-26", "2024-11-05"];

const INSTRUCTIONS: &str = "\
driftless adds a dub (audio or subtitles) from another release of a film (the donor) to a target \
release, in sync, without re-encoding the video, and verifies the result. Typical flow: find_media \
in the folder, probe the files (tracks, languages, codecs), analyze TARGET + DONOR(s) to see speed, \
offsets, segments and the plan, then mux (it analyzes again, writes the output and verifies it; \
PASS and UNVERIFIED (sync not measurable) keep the file, FAIL deletes it). analyze, mux, verify and batch return a job_id: call \
job_status with wait_seconds (up to 60) until status is no longer running. Options are the CLI \
flags without dashes (codec, add, lang, title, output, force, nudge_ms...). Use absolute paths. \
Outputs are as large as the target (8-16 GB): write them where there is room, never overwrite \
without the user's consent (force).";

/// One background command.
struct Job {
    id: String,
    tool: String,
    started: Instant,
    cancel: AtomicBool,
    state: Mutex<JobState>,
}

#[derive(Default)]
struct JobState {
    /// `running`, `done`, `failed` or `cancelled`.
    status: &'static str,
    stage: String,
    fraction: f64,
    info: Vec<String>,
    output: String,
    exit_code: Option<i32>,
    error: Option<String>,
    /// Parsed `--report` file of a mux.
    report: Option<Value>,
    report_path: Option<PathBuf>,
}

impl Progress for Job {
    fn event(&self, e: Event) {
        let mut s = self.state.lock().unwrap();
        match e {
            Event::Stage(x) => {
                s.stage = x;
                s.fraction = 0.0;
            }
            Event::Fraction(f) => s.fraction = f,
            Event::Info(x) => {
                if s.info.len() >= 200 {
                    s.info.remove(0);
                }
                s.info.push(x);
            }
            Event::Probe(_) => {}
        }
    }

    fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }
}

impl Out for Job {
    fn line(&self, s: &str) {
        let mut st = self.state.lock().unwrap();
        st.output.push_str(s);
        st.output.push('\n');
    }
    fn progress(&self) -> &dyn Progress {
        self
    }
}

impl Job {
    fn status(&self, full: bool) -> Value {
        let s = self.state.lock().unwrap();
        let running = s.status == "running";
        let mut v = json!({
            "job_id": self.id,
            "tool": self.tool,
            "status": s.status,
            "elapsed_s": self.started.elapsed().as_secs(),
        });
        if running {
            v["stage"] = json!(s.stage);
            v["percent"] = json!((s.fraction * 100.0).round());
            v["recent_info"] = json!(s.info.iter().rev().take(5).rev().collect::<Vec<_>>());
        }
        if full || !running {
            v["output"] = json!(s.output);
        }
        if let Some(c) = s.exit_code {
            v["exit_code"] = json!(c);
            v["meaning"] = json!(match c {
                0 => "success (mux/verify: verification passed)",
                2 => "verification failed",
                3 => "written but unverified: a track's sync could not be measured (check it by ear)",
                130 => "cancelled",
                _ => "error",
            });
        }
        if let Some(e) = &s.error {
            v["error"] = json!(e);
        }
        if let Some(r) = &s.report {
            v["verification"] = r.get("verification").cloned().unwrap_or(Value::Null);
        }
        v
    }
}

type Jobs = Arc<Mutex<BTreeMap<String, (Arc<Job>, std::thread::JoinHandle<()>)>>>;

pub fn serve() -> Result<()> {
    let jobs: Jobs = Arc::default();
    let stdin = std::io::stdin();
    let mut next = 1usize;
    for line in stdin.lock().lines() {
        let line = line.context("reading stdin")?;
        if line.trim().is_empty() {
            continue;
        }
        let reply = match serde_json::from_str::<Value>(&line) {
            Ok(msg) => handle(&msg, &jobs, &mut next),
            Err(e) => Some(error(Value::Null, -32700, &format!("parse error: {e}"))),
        };
        if let Some(r) = reply {
            let mut out = std::io::stdout().lock();
            writeln!(out, "{r}")?;
            out.flush()?;
        }
    }
    // The client went away: stop running jobs so they delete their partial files.
    let all: Vec<_> = std::mem::take(&mut *jobs.lock().unwrap()).into_values().collect();
    for (j, _) in &all {
        j.cancel.store(true, Ordering::Relaxed);
    }
    for (_, h) in all {
        let _ = h.join();
    }
    Ok(())
}

fn error(id: Value, code: i64, msg: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": msg } })
}

/// Answer one message (`None` for notifications).
fn handle(msg: &Value, jobs: &Jobs, next: &mut usize) -> Option<Value> {
    let id = msg.get("id").cloned();
    let method = msg.get("method").and_then(Value::as_str).unwrap_or("");
    let params = msg.get("params").cloned().unwrap_or(Value::Null);
    let id = id?; // notifications (initialized, cancelled) need no answer
    let result = match method {
        "initialize" => {
            let asked = params.get("protocolVersion").and_then(Value::as_str).unwrap_or("");
            let version = if PROTOCOLS.contains(&asked) { asked } else { PROTOCOLS[0] };
            json!({
                "protocolVersion": version,
                "capabilities": { "tools": {} },
                "serverInfo": { "name": "driftless", "version": driftless_core::VERSION },
                "instructions": INSTRUCTIONS,
            })
        }
        "ping" => json!({}),
        "tools/list" => json!({ "tools": tool_list() }),
        "tools/call" => {
            let name = params.get("name").and_then(Value::as_str).unwrap_or("");
            let args = params.get("arguments").cloned().unwrap_or(json!({}));
            match call(name, &args, jobs, next) {
                Ok(v) => json!({
                    "content": [{ "type": "text", "text": serde_json::to_string_pretty(&v).unwrap_or_default() }],
                    "structuredContent": v,
                    "isError": false,
                }),
                Err(e) => json!({ "content": [{ "type": "text", "text": format!("{e:#}") }], "isError": true }),
            }
        }
        _ => return Some(error(id, -32601, &format!("method not found: {method}"))),
    };
    Some(json!({ "jsonrpc": "2.0", "id": id, "result": result }))
}

fn str_arg<'a>(args: &'a Value, k: &str) -> Result<&'a str> {
    args.get(k).and_then(Value::as_str).filter(|s| !s.is_empty()).with_context(|| format!("`{k}` is required"))
}

fn list_arg(args: &Value, k: &str) -> Result<Vec<String>> {
    let v = args.get(k).and_then(Value::as_array).with_context(|| format!("`{k}` (a list) is required"))?;
    let l: Vec<String> = v.iter().filter_map(|x| x.as_str().map(String::from)).collect();
    if l.is_empty() {
        bail!("`{k}` needs at least one entry");
    }
    Ok(l)
}

/// `{"codec": "eac3", "add": ["D1:a0"], "force": true}` → `--codec eac3 --add D1:a0 --force`.
fn flags(options: Option<&Value>) -> Result<Vec<String>> {
    let mut v = Vec::new();
    let Some(o) = options else { return Ok(v) };
    let Some(o) = o.as_object() else { bail!("`options` must be an object") };
    for (k, x) in o {
        let flag = format!("--{}", k.trim_start_matches('-').replace('_', "-"));
        let scalar = |x: &Value| -> Result<String> {
            match x {
                Value::String(s) => Ok(s.clone()),
                Value::Number(n) => Ok(n.to_string()),
                _ => bail!("option `{k}`: expected a string or number"),
            }
        };
        match x {
            Value::Null | Value::Bool(false) => {}
            Value::Bool(true) => v.push(flag),
            Value::Array(items) => {
                for i in items {
                    v.push(flag.clone());
                    v.push(scalar(i)?);
                }
            }
            x => {
                v.push(flag);
                v.push(scalar(x)?);
            }
        }
    }
    Ok(v)
}

fn call(name: &str, args: &Value, jobs: &Jobs, next: &mut usize) -> Result<Value> {
    let opts = args.get("options");
    let mut argv: Vec<String> = vec!["driftless".into(), "-q".into()];
    let mut report = None;
    match name {
        "probe" => {
            let tools = Tools::locate()?;
            let m = probe(&tools, &PathBuf::from(str_arg(args, "path")?))?;
            return Ok(serde_json::to_value(m)?);
        }
        "doctor" => return Ok(serde_json::to_value(driftless_core::tools::check())?),
        "find_media" => {
            let dir = PathBuf::from(str_arg(args, "dir")?);
            let files = driftless_core::batch::media_files(&dir).with_context(|| dir.display().to_string())?;
            let l: Vec<Value> = files
                .iter()
                .map(|f| {
                    let size = std::fs::metadata(f).map(|m| m.len()).unwrap_or(0);
                    json!({ "path": f, "size_bytes": size, "size": driftless_core::report::size(size) })
                })
                .collect();
            return Ok(json!({ "dir": dir, "files": l }));
        }
        "job_status" => {
            let id = str_arg(args, "job_id")?;
            let job = jobs.lock().unwrap().get(id).map(|j| j.0.clone()).with_context(|| format!("no job {id}"))?;
            let wait = args.get("wait_seconds").and_then(Value::as_f64).unwrap_or(0.0).clamp(0.0, 60.0);
            let until = Instant::now() + Duration::from_secs_f64(wait);
            while job.state.lock().unwrap().status == "running" && Instant::now() < until {
                std::thread::sleep(Duration::from_millis(200));
            }
            let full = args.get("full_output").and_then(Value::as_bool).unwrap_or(false);
            return Ok(job.status(full));
        }
        "job_cancel" => {
            let id = str_arg(args, "job_id")?;
            let job = jobs.lock().unwrap().get(id).map(|j| j.0.clone()).with_context(|| format!("no job {id}"))?;
            job.cancel.store(true, Ordering::Relaxed);
            return Ok(json!({ "job_id": id, "cancel_requested": true }));
        }
        "job_list" => {
            let l: Vec<Value> = jobs.lock().unwrap().values().map(|j| j.0.status(false)).collect();
            let l: Vec<Value> = l
                .into_iter()
                .map(|mut v| {
                    v.as_object_mut().map(|o| o.remove("output"));
                    v
                })
                .collect();
            return Ok(json!({ "jobs": l }));
        }
        "analyze" | "mux" => {
            argv.push(name.into());
            argv.push(str_arg(args, "target")?.into());
            argv.extend(list_arg(args, "donors")?);
            if name == "analyze" && args.get("json").and_then(Value::as_bool) == Some(true) {
                argv.push("--json".into());
            }
            if name == "mux" {
                let path = std::env::temp_dir().join(format!("driftless-mcp-{}-{}.json", std::process::id(), next));
                argv.push("--report".into());
                argv.push(path.display().to_string());
                report = Some(path);
            }
        }
        "verify" => {
            argv.push("verify".into());
            argv.push(str_arg(args, "output")?.into());
            argv.push("--target".into());
            argv.push(str_arg(args, "target")?.into());
            argv.push("--json".into());
        }
        "batch" => {
            argv.push("batch".into());
            argv.push(str_arg(args, "targets")?.into());
            argv.extend(list_arg(args, "donor_dirs")?);
        }
        _ => bail!("unknown tool {name}"),
    }
    argv.extend(flags(opts)?);
    let cli = Cli::try_parse_from(&argv).map_err(|e| anyhow::anyhow!("{}", e.render()))?;
    let cmd = cli.cmd.context("no command")?;

    let id = format!("job-{next}");
    *next += 1;
    let job = Arc::new(Job {
        id: id.clone(),
        tool: name.into(),
        started: Instant::now(),
        cancel: AtomicBool::new(false),
        state: Mutex::new(JobState { status: "running", report_path: report, ..JobState::default() }),
    });
    let j = job.clone();
    let handle = std::thread::spawn(move || {
        let r = crate::run(cmd, &*j);
        let mut s = j.state.lock().unwrap();
        match r {
            Ok(code) => {
                s.status = "done";
                s.exit_code = Some(code);
            }
            Err(e) => {
                s.status = if j.cancelled() { "cancelled" } else { "failed" };
                s.exit_code = Some(if j.cancelled() { 130 } else { 1 });
                s.error = Some(format!("{e:#}"));
            }
        }
        if let Some(p) = s.report_path.take() {
            s.report = std::fs::read(&p).ok().and_then(|b| serde_json::from_slice(&b).ok());
            let _ = std::fs::remove_file(&p);
        }
    });
    jobs.lock().unwrap().insert(id.clone(), (job, handle));
    Ok(json!({
        "job_id": id,
        "status": "running",
        "next": "call job_status with this job_id and wait_seconds (up to 60) until status is not running",
    }))
}

fn tool_list() -> Value {
    let options = |what: &str| {
        json!({
            "type": "object",
            "description": format!(
                "{what} Keys are the CLI flags without dashes, underscores for hyphens; true for a switch, \
                 a list for repeatable flags. See `driftless mux --help`."
            ),
            "additionalProperties": true,
        })
    };
    let mux_opts = "Analysis: target_track, ref_track, speed (\"1001/1000\"), sensitivity (\"0.5\" or [\"D2=0.3\"], 0 = one offset), drift (auto|off|on), min_segment_probes, min_segment_length, min_confidence, step, window, linear, no_cache. Tracks: output \
        (absolute .mkv path; default <target>.<langs>.mkv next to the target), add ([\"D1:a0\",\"D2:s1\"]: exactly \
        these donor tracks; default: per donor the first audio language the target lacks), keep_audio / keep_subs \
        (\"all\", \"none\", \"0,2\"), lang ([\"ger\"] or [\"D1:a0=ger\",\"T:a0=eng\"]), title (same forms), codec \
        (auto|copy|flac|aac|ac3|eac3|opus; auto copies when nothing is stretched or spliced, else FLAC), bitrate \
        (\"640k\"), sample_rate, default (true = the first added audio track, or \"D1:a0\"), nudge_ms ([\"40\"] or \
        [\"D2=40\"]), segment_nudge_ms ([\"D1:3=40\"]), no_fill, muxer (auto|ffmpeg|mkvmerge), strict_interleave, \
        no_chapters, no_attachments, order (\"D1:a0,T:a0,D1:s0\": these output tracks first, per kind; the rest \
        follow in the default order). Mux: threshold_ms (40), keep_failed, force (overwrite an existing output; \
        ask the user first), integrity.";
    let path = |d: &str| json!({ "type": "string", "description": d });
    let files = |d: &str| json!({ "type": "array", "items": { "type": "string" }, "minItems": 1, "description": d });
    let job = json!({ "type": "object", "properties": { "job_id": { "type": "string" } }, "required": ["job_id"] });
    json!([
        {
            "name": "doctor",
            "title": "Check the installation",
            "description": "Whether ffmpeg, ffprobe (required; with the encoders and filters driftless uses) and \
                the optional tools (mkvmerge, xdg-open) are found: per entry name, ok, required, detail and a \
                download url when missing. Call it when a job fails to start.",
            "inputSchema": { "type": "object", "properties": {} },
            "annotations": { "readOnlyHint": true },
        },
        {
            "name": "find_media",
            "title": "Find media files",
            "description": "List the media files (video and audio) in a folder, with sizes. Not recursive.",
            "inputSchema": { "type": "object", "properties": { "dir": path("Absolute folder path") }, "required": ["dir"] },
            "annotations": { "readOnlyHint": true },
        },
        {
            "name": "probe",
            "title": "Probe a file",
            "description": "Tracks of a media file: video (codec, size, fps), audio (codec, channels, language, \
                title, default, bitrate), subtitles, duration. Track numbers are 0-based per kind, as used by \
                `add` (D1:a0) and `keep_audio`.",
            "inputSchema": { "type": "object", "properties": { "path": path("Absolute file path") }, "required": ["path"] },
            "annotations": { "readOnlyHint": true },
        },
        {
            "name": "analyze",
            "title": "Analyze (read-only)",
            "description": "Start a job measuring each donor against the target: speed, offset curve, edit-step \
                segments, gaps (scenes missing in the dub), warnings, then the plan (which tracks go into the \
                output, codecs and expected sizes). Writes nothing. Takes 1-3 minutes per donor. Returns a job_id.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "target": path("The release whose video is kept (absolute path)"),
                    "donors": files("Releases or audio files carrying the dub or subtitles (D1, D2, ... in this order)"),
                    "json": { "type": "boolean", "description": "Full analysis and plan as JSON instead of text (large)" },
                    "options": options(mux_opts),
                },
                "required": ["target", "donors"],
            },
            "annotations": { "readOnlyHint": true },
        },
        {
            "name": "mux",
            "title": "Mux and verify",
            "description": "Start a job that analyzes, writes the target with the donor tracks added (video copied, \
                not re-encoded) and verifies the result (track counts, tags, interleaving, sync along the whole \
                film). PASS keeps the file; UNVERIFIED (a track's sync not measurable) keeps it too; FAIL deletes it unless keep_failed. Several minutes; the output is \
                about as large as the target. Fails when the output exists, unless force. Returns a job_id.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "target": path("The release whose video is kept (absolute path)"),
                    "donors": files("Releases or audio files carrying the dub or subtitles (D1, D2, ...)"),
                    "options": options(mux_opts),
                },
                "required": ["target", "donors"],
            },
            "annotations": { "destructiveHint": false, "idempotentHint": false },
        },
        {
            "name": "verify",
            "title": "Verify a muxed file",
            "description": "Start a job re-measuring the sync of an already muxed file's audio track against its \
                target. Returns a job_id.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "output": path("The muxed file (absolute path)"),
                    "target": path("The original target release"),
                    "options": options("track (output audio track, default the last), target_track, expect_ms, threshold_ms."),
                },
                "required": ["output", "target"],
            },
            "annotations": { "readOnlyHint": true },
        },
        {
            "name": "batch",
            "title": "Batch over folders",
            "description": "Start a job pairing every target in a folder with donors from other folders (by \
                S01E02 or film title), then mux and verify each pair; targets that already have the language or \
                whose output exists are skipped. Use options {\"dry_run\": true} first to see the pairing. \
                Returns a job_id.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "targets": path("Folder with the targets"),
                    "donor_dirs": files("Folders with donors (D1, D2, ...)"),
                    "options": options(&format!("dry_run, out_dir, and the mux options except output. {mux_opts}")),
                },
                "required": ["targets", "donor_dirs"],
            },
            "annotations": { "destructiveHint": false },
        },
        {
            "name": "job_status",
            "title": "Job status",
            "description": "Status of a job: running (stage, percent, recent info), done (output text, exit_code \
                0 = success / 2 = verification failed, verification details for mux), failed or cancelled \
                (error). wait_seconds (max 60) waits for the job to end before answering.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "job_id": { "type": "string" },
                    "wait_seconds": { "type": "number", "minimum": 0, "maximum": 60 },
                    "full_output": { "type": "boolean", "description": "Include the text so far while running" },
                },
                "required": ["job_id"],
            },
            "annotations": { "readOnlyHint": true },
        },
        {
            "name": "job_cancel",
            "title": "Cancel a job",
            "description": "Stop a running job cleanly (ffmpeg stopped, partial files deleted).",
            "inputSchema": job,
        },
        {
            "name": "job_list",
            "title": "List jobs",
            "description": "Every job of this session with its status.",
            "inputSchema": { "type": "object", "properties": {} },
            "annotations": { "readOnlyHint": true },
        },
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rpc(jobs: &Jobs, next: &mut usize, method: &str, params: Value) -> Value {
        handle(&json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params }), jobs, next).unwrap()
    }

    #[test]
    fn options_become_cli_flags() {
        let f = flags(Some(&json!({ "codec": "eac3", "add": ["D1:a0", "D1:s2"], "force": true, "no_fill": false,
            "threshold_ms": 30 })))
        .unwrap();
        assert_eq!(f, ["--add", "D1:a0", "--add", "D1:s2", "--codec", "eac3", "--force", "--threshold-ms", "30"]);
        assert!(flags(Some(&json!({ "lang": { "x": 1 } }))).is_err());
    }

    #[test]
    fn speaks_the_protocol() {
        let jobs = Jobs::default();
        let mut next = 1;
        let init = rpc(&jobs, &mut next, "initialize", json!({ "protocolVersion": "2025-03-26" }));
        assert_eq!(init["result"]["protocolVersion"], "2025-03-26");
        assert!(
            handle(&json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }), &jobs, &mut next).is_none()
        );
        let list = rpc(&jobs, &mut next, "tools/list", json!({}));
        let names: Vec<&str> =
            list["result"]["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap()).collect();
        assert!(names.contains(&"mux") && names.contains(&"job_status"));
        assert_eq!(rpc(&jobs, &mut next, "nope", json!({}))["error"]["code"], -32601);
    }

    #[test]
    fn bad_options_are_tool_errors_not_jobs() {
        let jobs = Jobs::default();
        let mut next = 1;
        let r = rpc(
            &jobs,
            &mut next,
            "tools/call",
            json!({ "name": "mux",
            "arguments": { "target": "/m/t.mkv", "donors": ["/m/d.mp4"], "options": { "codec": "mp9" } } }),
        );
        assert_eq!(r["result"]["isError"], true);
        assert!(r["result"]["content"][0]["text"].as_str().unwrap().contains("mp9"));
        let r = rpc(&jobs, &mut next, "tools/call", json!({ "name": "mux", "arguments": { "target": "/m/t.mkv" } }));
        assert_eq!(r["result"]["isError"], true);
        assert!(jobs.lock().unwrap().is_empty());
    }
}
