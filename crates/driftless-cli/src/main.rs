//! `driftless` command-line interface and terminal UI.

mod report;
mod tui;

use anyhow::{Result, bail};
use clap::{Args, Parser, Subcommand};
use driftless_core::analyze::{self, AnalyzeOptions};
use driftless_core::pipeline::{self, MuxOptions};
use driftless_core::verify;
use driftless_core::{Codec, Event, Plan, PlanOptions, Progress, Rational, Tools, decode, probe};
use serde_json::json;
use std::io::{IsTerminal, Write};
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Parser)]
#[command(
    name = "driftless",
    version,
    about = "Add a dub from another release to a video, in sync, without re-encoding the video",
    long_about = "Add a dub from another release to a video, in sync, without re-encoding the video.\n\n\
                  Without a subcommand the terminal UI starts."
)]
struct Cli {
    #[command(subcommand)]
    cmd: Option<Cmd>,
    /// No progress output on stderr.
    #[arg(long, short, global = true)]
    quiet: bool,
}

#[derive(Subcommand)]
enum Cmd {
    /// Measure offset and speed between target and donor (read-only); print the offset curve and plan.
    Analyze {
        #[command(flatten)]
        common: Common,
        #[command(flatten)]
        track: TrackOpts,
        /// Print the full analysis and plan as JSON on stdout.
        #[arg(long)]
        json: bool,
    },
    /// Analyze, add the donor track to a copy of the target, and verify the result.
    Mux {
        #[command(flatten)]
        common: Common,
        #[command(flatten)]
        track: TrackOpts,
        #[command(flatten)]
        out: OutputOpts,
    },
    /// Re-measure the sync of an already muxed file against its target.
    Verify {
        /// The muxed file.
        output: PathBuf,
        /// The original target release.
        #[arg(long)]
        target: PathBuf,
        /// Audio track of the output to check (default: the last one).
        #[arg(long)]
        track: Option<usize>,
        /// Target audio track used as reference (default: default-flagged or first).
        #[arg(long)]
        target_track: Option<usize>,
        /// Offset the track is expected to have (an intentional nudge), in milliseconds.
        #[arg(long, default_value_t = 0.0, allow_negative_numbers = true)]
        expect_ms: f64,
        #[arg(long, default_value_t = 40.0)]
        threshold_ms: f64,
        /// Also prove the copied streams are bit-identical (reads both files completely).
        #[arg(long)]
        integrity: bool,
        #[arg(long)]
        json: bool,
    },
    /// Interactive terminal UI (the default without a subcommand).
    Tui {
        /// The release whose video is kept.
        target: Option<PathBuf>,
        /// The release carrying the dub.
        donor: Option<PathBuf>,
    },
}

#[derive(Args)]
struct Common {
    /// The release whose video is kept.
    target: PathBuf,
    /// The release (or audio file) carrying the dub.
    donor: PathBuf,
    /// Target audio track used as reference (0-based among audio tracks).
    #[arg(long)]
    target_track: Option<usize>,
    /// Donor audio track to add (default: the first language the target lacks).
    #[arg(long)]
    donor_track: Option<usize>,
    /// Donor audio track used for analysis (default: same language as the target reference, else the dub).
    #[arg(long)]
    ref_track: Option<usize>,
    /// Force the donor speed factor, e.g. 1001/1000 or 25/24 (default: detect).
    #[arg(long, value_parser = parse_rational)]
    speed: Option<Rational>,
    /// Seconds between fine probes.
    #[arg(long, default_value_t = 10.0)]
    step: f64,
    /// Do not read or write the envelope cache.
    #[arg(long)]
    no_cache: bool,
    /// Use one offset for the whole film even when edit steps were detected.
    #[arg(long)]
    linear: bool,
}

/// How the new track is written.
#[derive(Args)]
struct TrackOpts {
    /// Output file (Matroska). Default: `<target>.<lang>.mkv` next to the target.
    #[arg(long, short)]
    output: Option<PathBuf>,
    /// Language of the added track (any ISO 639 form: de, deu, ger, German).
    #[arg(long)]
    lang: Option<String>,
    /// Title of the added track. Default: the language name.
    #[arg(long)]
    title: Option<String>,
    /// Codec: auto (copy when no stretch/splice is needed, else flac), copy, flac, aac, ac3, eac3, opus.
    #[arg(long, default_value = "auto", value_parser = ["auto", "copy", "flac", "aac", "ac3", "eac3", "opus"])]
    codec: String,
    /// Bitrate for lossy codecs (default ~96k per channel).
    #[arg(long)]
    bitrate: Option<String>,
    /// Sample rate of a re-encoded track; 0 keeps the donor's.
    #[arg(long, default_value_t = 48_000)]
    sample_rate: u32,
    /// Make the new track the default audio track (clears only the default flag of the others).
    #[arg(long)]
    default: bool,
    /// Manual adjustment in milliseconds on top of the measurement (positive delays the new track).
    #[arg(long, default_value_t = 0.0, allow_negative_numbers = true)]
    nudge_ms: f64,
    /// Leave stretches without dub silent instead of filling them with the original audio.
    #[arg(long)]
    no_fill: bool,
}

#[derive(Args)]
struct OutputOpts {
    /// Verification threshold in milliseconds.
    #[arg(long, default_value_t = 40.0)]
    threshold_ms: f64,
    /// Keep the output when verification fails (renamed to `*.FAILED.mkv`).
    #[arg(long)]
    keep_failed: bool,
    /// Overwrite an existing output file.
    #[arg(long)]
    force: bool,
    /// Also prove the copied streams are bit-identical (reads target and output completely).
    #[arg(long)]
    integrity: bool,
    /// Write a JSON report (analysis, plan, verification) to this file.
    #[arg(long)]
    report: Option<PathBuf>,
}

fn parse_rational(s: &str) -> Result<Rational, String> {
    if let Some(r) = Rational::parse(s) {
        return Ok(r);
    }
    let f: f64 = s.parse().map_err(|_| format!("not a speed: {s}"))?;
    Ok(Rational::new((f * 1e6).round() as i64, 1_000_000))
}

/// Stage lines plus an in-place percentage on a terminal; Ctrl-C requests cancellation.
struct Term {
    quiet: bool,
    tty: bool,
    stage: Mutex<(String, i64)>,
    cancel: AtomicBool,
}

impl Progress for Term {
    fn event(&self, e: Event) {
        if self.quiet {
            return;
        }
        let mut st = self.stage.lock().unwrap();
        let mut err = std::io::stderr().lock();
        match e {
            Event::Stage(s) => {
                if self.tty && st.1 >= 0 {
                    let _ = writeln!(err);
                }
                let _ = write!(err, "• {s}");
                if !self.tty {
                    let _ = writeln!(err);
                }
                *st = (s, 0);
            }
            Event::Fraction(f) => {
                let pct = (f * 100.0) as i64;
                if self.tty && pct != st.1 {
                    let _ = write!(err, "\r• {} {pct:>3}%", st.0);
                    st.1 = pct;
                }
            }
            Event::Info(s) => {
                if self.tty {
                    let _ = write!(err, "\r\x1b[K");
                }
                let _ = writeln!(err, "  {s}");
                if self.tty {
                    let _ = write!(err, "• {}", st.0);
                }
            }
            Event::Probe(_) => {}
        }
        let _ = err.flush();
    }

    fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }
}

impl Term {
    fn done(&self) {
        if !self.quiet && self.tty {
            eprintln!();
        }
        self.stage.lock().unwrap().1 = -1;
    }
}

static TERM: std::sync::OnceLock<Term> = std::sync::OnceLock::new();

fn main() {
    let cli = Cli::parse();
    let cmd = cli.cmd.unwrap_or(Cmd::Tui { target: None, donor: None });
    if let Cmd::Tui { target, donor } = cmd {
        if let Err(e) = tui::run(target, donor) {
            eprintln!("error: {e:#}");
            std::process::exit(1);
        }
        return;
    }
    let term = TERM.get_or_init(|| Term {
        quiet: cli.quiet,
        tty: std::io::stderr().is_terminal(),
        stage: Mutex::new((String::new(), -1)),
        cancel: AtomicBool::new(false),
    });
    // First Ctrl-C: cancel cleanly (ffmpeg stopped, partial file deleted). Second: hard exit.
    let _ = ctrlc::set_handler(|| {
        let t = TERM.get().unwrap();
        if t.cancel.swap(true, Ordering::Relaxed) {
            std::process::exit(130);
        }
    });
    match run(cmd, term) {
        Ok(code) => std::process::exit(code),
        Err(e) => {
            term.done();
            eprintln!("error: {e:#}");
            std::process::exit(if term.cancelled() { 130 } else { 1 });
        }
    }
}

fn analyze_opts(c: &Common) -> AnalyzeOptions {
    AnalyzeOptions {
        target_track: c.target_track,
        dub_track: c.donor_track,
        ref_track: c.ref_track,
        force_speed: c.speed,
        probe_step: c.step,
        cache_dir: if c.no_cache { None } else { decode::default_cache_dir() },
        ..AnalyzeOptions::default()
    }
}

fn plan_opts(c: &Common, t: TrackOpts) -> PlanOptions {
    PlanOptions {
        dub_track: c.donor_track,
        language: t.lang,
        title: t.title,
        output: t.output,
        linear: c.linear,
        codec: Codec::parse(&t.codec),
        bitrate: t.bitrate,
        sample_rate: Some(t.sample_rate),
        default: t.default,
        nudge: t.nudge_ms / 1000.0,
        no_fill: t.no_fill,
    }
}

fn print(lines: Vec<String>) {
    println!("{}", lines.join("\n"));
}

fn run(cmd: Cmd, term: &Term) -> Result<i32> {
    let tools = Tools::locate()?;
    match cmd {
        Cmd::Analyze { common, track, json } => {
            let (t, d) = (probe(&tools, &common.target)?, probe(&tools, &common.donor)?);
            let a = analyze::analyze(&tools, &t, &d, &analyze_opts(&common), term)?;
            term.done();
            let plan = Plan::build(&a, &t, &d, &plan_opts(&common, track))?;
            if json {
                println!("{}", serde_json::to_string_pretty(&json!({ "analysis": a, "plan": plan }))?);
            } else {
                print(report::analysis_lines(&a));
                println!();
                print(report::plan_lines(&plan, &d));
            }
            Ok(0)
        }
        Cmd::Mux { common, track, out } => {
            let (t, d) = (probe(&tools, &common.target)?, probe(&tools, &common.donor)?);
            let opts = analyze_opts(&common);
            let mux_opts = MuxOptions {
                threshold_ms: out.threshold_ms,
                keep_failed: out.keep_failed,
                force: out.force,
                integrity: out.integrity,
                cache_dir: opts.cache_dir.clone(),
            };
            // Fail on an existing output before spending minutes on analysis.
            let popts = plan_opts(&common, track);
            if let Some(o) = &popts.output {
                if o.exists() && !out.force {
                    bail!("{} exists (use --force to overwrite)", o.display());
                }
            }
            let a = analyze::analyze(&tools, &t, &d, &opts, term)?;
            let plan = Plan::build(&a, &t, &d, &popts)?;
            pipeline::check_output(&plan, out.force)?;
            term.done();
            print(report::analysis_lines(&a));
            println!();
            print(report::plan_lines(&plan, &d));
            let r = pipeline::mux_and_verify(&tools, &plan, &t, &d, &mux_opts, term)?;
            term.done();
            println!();
            print(report::verification_lines(&r.verification));
            if let Some(path) = &out.report {
                let body = json!({ "analysis": a, "plan": plan, "verification": r.verification });
                std::fs::write(path, serde_json::to_string_pretty(&body)?)?;
            }
            match (&r.file, r.pass) {
                (Some(f), true) => println!("\nPASS  wrote {}", f.display()),
                (Some(f), false) => println!("\nFAIL  verification failed; kept {}", f.display()),
                (None, _) => println!("\nFAIL  verification failed; output removed (use --keep-failed to keep it)"),
            }
            Ok(if r.pass { 0 } else { 2 })
        }
        Cmd::Verify { output, target, track, target_track, expect_ms, threshold_ms, integrity, json } => {
            let t = probe(&tools, &target)?;
            let o = probe(&tools, &output)?;
            let ref_track = analyze::pick_target_track(&t, target_track)?;
            let new = track.unwrap_or(o.audio.len().saturating_sub(1));
            let lang = o.audio.get(new).and_then(|a| a.language.clone());
            let cache = decode::default_cache_dir();
            let mut v = verify::verify(
                &tools,
                &output,
                &t,
                ref_track,
                new,
                lang.as_deref(),
                expect_ms / 1000.0,
                threshold_ms,
                cache.as_deref(),
                term,
            )?;
            if integrity {
                let c = verify::integrity(&tools, &t, &output, term)?;
                v.pass &= c.pass;
                v.checks.push(c);
            }
            term.done();
            if json {
                println!("{}", serde_json::to_string_pretty(&v)?);
            } else {
                print(report::verification_lines(&v));
                println!("\n{}", if v.pass { "PASS" } else { "FAIL" });
            }
            Ok(if v.pass { 0 } else { 2 })
        }
        Cmd::Tui { .. } => unreachable!("handled in main"),
    }
}
