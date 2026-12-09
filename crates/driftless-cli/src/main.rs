//! `driftless` command-line interface.

use anyhow::{Context, Result, bail};
use clap::{Args, Parser, Subcommand};
use driftless_core::analyze::{self, Analysis, AnalyzeOptions};
use driftless_core::plan::PlanSegment;
use driftless_core::verify::{self, Verification};
use driftless_core::{Event, Plan, Progress, Rational, Tools, decode, lang, mux, probe};
use serde_json::json;
use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

#[derive(Parser)]
#[command(
    name = "driftless",
    version,
    about = "Add a dub from another release to a video, in sync, without re-encoding the video"
)]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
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
        /// Print the full analysis as JSON on stdout.
        #[arg(long)]
        json: bool,
    },
    /// Analyze, add the donor track to a copy of the target, and verify the result.
    Mux {
        #[command(flatten)]
        common: Common,
        /// Output file (Matroska). Default: `<target>.<lang>.mkv` next to the target.
        #[arg(long, short)]
        output: Option<PathBuf>,
        /// Language of the added track (any ISO 639 form: de, deu, ger, German).
        #[arg(long)]
        lang: Option<String>,
        /// Title of the added track. Default: the language name.
        #[arg(long)]
        title: Option<String>,
        /// Verification threshold in milliseconds.
        #[arg(long, default_value_t = 40.0)]
        threshold_ms: f64,
        /// Keep the output when verification fails (renamed to `*.FAILED.mkv`).
        #[arg(long)]
        keep_failed: bool,
        /// Overwrite an existing output file.
        #[arg(long)]
        force: bool,
        /// Write a JSON report (analysis, plan, verification) to this file.
        #[arg(long)]
        report: Option<PathBuf>,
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
        #[arg(long, default_value_t = 40.0)]
        threshold_ms: f64,
        #[arg(long)]
        json: bool,
    },
}

#[derive(Args)]
struct Common {
    /// The release whose video is kept.
    target: PathBuf,
    /// The release carrying the dub.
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

fn parse_rational(s: &str) -> Result<Rational, String> {
    if let Some(r) = Rational::parse(s) {
        return Ok(r);
    }
    let f: f64 = s.parse().map_err(|_| format!("not a speed: {s}"))?;
    Ok(Rational::new((f * 1e6).round() as i64, 1_000_000))
}

/// Stage lines plus an in-place percentage on a terminal.
struct Term {
    quiet: bool,
    tty: bool,
    stage: Mutex<(String, i64)>,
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
        }
        let _ = err.flush();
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

fn main() {
    let cli = Cli::parse();
    let term = Term { quiet: cli.quiet, tty: std::io::stderr().is_terminal(), stage: Mutex::new((String::new(), -1)) };
    match run(cli.cmd, &term) {
        Ok(code) => std::process::exit(code),
        Err(e) => {
            term.done();
            eprintln!("error: {e:#}");
            std::process::exit(1);
        }
    }
}

fn analyze_opts(c: &Common) -> AnalyzeOptions {
    AnalyzeOptions {
        target_track: c.target_track,
        donor_track: c.ref_track,
        force_speed: c.speed,
        probe_step: c.step,
        cache_dir: if c.no_cache { None } else { decode::default_cache_dir() },
        ..AnalyzeOptions::default()
    }
}

fn run(cmd: Cmd, term: &Term) -> Result<i32> {
    let tools = Tools::locate()?;
    match cmd {
        Cmd::Analyze { common, json } => {
            let (t, d) = (probe(&tools, &common.target)?, probe(&tools, &common.donor)?);
            let a = analyze::analyze(&tools, &t, &d, &analyze_opts(&common), term)?;
            term.done();
            let dub = analyze::pick_dub_track(&t, &d, common.donor_track)?;
            let plan = build_plan(&a, &t, &d, dub, None, None, None, !common.linear)?;
            if json {
                println!("{}", serde_json::to_string_pretty(&json!({ "analysis": a, "plan": plan }))?);
            } else {
                print_analysis(&a);
                print_plan(&plan, &d);
            }
            Ok(0)
        }
        Cmd::Mux { common, output, lang, title, threshold_ms, keep_failed, force, report } => {
            let (t, d) = (probe(&tools, &common.target)?, probe(&tools, &common.donor)?);
            let opts = analyze_opts(&common);
            let a = analyze::analyze(&tools, &t, &d, &opts, term)?;
            let dub = analyze::pick_dub_track(&t, &d, common.donor_track)?;
            let plan = build_plan(&a, &t, &d, dub, lang.as_deref(), title, output, !common.linear)?;
            if plan.output.exists() && !force {
                bail!("{} exists (use --force to overwrite)", plan.output.display());
            }
            term.done();
            print_analysis(&a);
            print_plan(&plan, &d);

            let partial = mux::partial_path(&plan.output);
            term.stage("muxing");
            let rendered = mux::render(&tools, &plan, &t, &d, &partial, term);
            if let Err(e) = rendered {
                let _ = std::fs::remove_file(&partial);
                return Err(e);
            }
            let v = verify::verify(
                &tools,
                &partial,
                &t,
                plan.target_ref_track,
                t.audio.len(),
                plan.language.as_deref(),
                threshold_ms,
                opts.cache_dir.as_deref(),
                term,
            );
            term.done();
            let v = match v {
                Ok(v) => v,
                Err(e) => {
                    let _ = std::fs::remove_file(&partial);
                    return Err(e.context("verification could not run; output removed"));
                }
            };
            print_verification(&v);
            if let Some(r) = report {
                std::fs::write(
                    &r,
                    serde_json::to_string_pretty(&json!({ "analysis": a, "plan": plan, "verification": v }))?,
                )
                .with_context(|| format!("writing {}", r.display()))?;
            }
            if v.pass {
                std::fs::rename(&partial, &plan.output)?;
                println!("\nPASS  wrote {}", plan.output.display());
                Ok(0)
            } else if keep_failed {
                let failed = plan.output.with_extension("FAILED.mkv");
                std::fs::rename(&partial, &failed)?;
                println!("\nFAIL  verification failed; kept {}", failed.display());
                Ok(2)
            } else {
                std::fs::remove_file(&partial)?;
                println!("\nFAIL  verification failed; output removed (use --keep-failed to keep it)");
                Ok(2)
            }
        }
        Cmd::Verify { output, target, track, target_track, threshold_ms, json } => {
            let t = probe(&tools, &target)?;
            let o = probe(&tools, &output)?;
            let ref_track = analyze::pick_target_track(&t, target_track)?;
            let new = track.unwrap_or(o.audio.len().saturating_sub(1));
            let lang = o.audio.get(new).and_then(|a| a.language.clone());
            let cache = decode::default_cache_dir();
            let v = verify::verify(
                &tools,
                &output,
                &t,
                ref_track,
                new,
                lang.as_deref(),
                threshold_ms,
                cache.as_deref(),
                term,
            )?;
            term.done();
            if json {
                println!("{}", serde_json::to_string_pretty(&v)?);
            } else {
                print_verification(&v);
                println!("\n{}", if v.pass { "PASS" } else { "FAIL" });
            }
            Ok(if v.pass { 0 } else { 2 })
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn build_plan(
    a: &Analysis,
    t: &probe::MediaInfo,
    d: &probe::MediaInfo,
    dub: usize,
    lang_arg: Option<&str>,
    title: Option<String>,
    output: Option<PathBuf>,
    piecewise: bool,
) -> Result<Plan> {
    let language = match lang_arg {
        Some(l) => Some(lang::normalize(l).with_context(|| format!("unknown language {l:?}"))?),
        None => {
            d.audio[dub].language.as_deref().and_then(lang::normalize).or_else(|| lang::guess_from_filename(&d.path))
        }
    };
    let segments = if piecewise && a.segments.len() > 1 {
        a.segments
            .iter()
            .enumerate()
            .map(|(i, s)| PlanSegment { start: if i == 0 { 0.0 } else { s.start }, offset: s.offset })
            .collect()
    } else {
        vec![PlanSegment { start: 0.0, offset: a.offset }]
    };
    let output = output.unwrap_or_else(|| mux::default_output(&t.path, language.map(|l| l.bib)));
    Ok(Plan {
        target: t.path.clone(),
        donor: d.path.clone(),
        donor_track: dub,
        target_ref_track: a.target.track,
        speed: a.speed,
        segments,
        language: language.map(|l| l.bib.to_string()),
        title: title.or_else(|| language.map(|l| l.name.to_string())),
        output,
    })
}

fn hms(t: f64) -> String {
    let s = t.abs().round() as i64;
    format!("{}{}:{:02}:{:02}", if t < 0.0 { "-" } else { "" }, s / 3600, s / 60 % 60, s % 60)
}

fn name(p: &Path) -> String {
    p.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
}

fn print_analysis(a: &Analysis) {
    let fps = |f: Option<Rational>| f.map(|f| format!("{:.3} fps ({f})", f.to_f64())).unwrap_or_else(|| "? fps".into());
    println!("target  {}  {}  {}", name(&a.target.path), fps(a.target_fps), a.target.description);
    println!("donor   {}  {}  {}", name(&a.donor.path), fps(a.donor_fps), a.donor.description);
    println!("\nspeed candidates (coarse search):");
    for c in &a.candidates {
        println!(
            "  {:>11}  {:<28} {:>2}/{:<2} windows agree  offset {:>+9.3} s{}",
            c.speed.to_string(),
            c.label,
            c.agreeing,
            c.windows,
            c.offset,
            if c.from_fps { "  [fps]" } else { "" }
        );
    }
    println!("\noffset curve (target - donor, every ~5 min):");
    let every = ((300.0 / a.probes.first().map(|_| 10.0).unwrap_or(10.0)) as usize).max(1);
    let mut probes: Vec<_> = a.probes.iter().filter(|p| p.confident).collect();
    probes.sort_by(|x, y| x.donor_time.total_cmp(&y.donor_time));
    for p in probes.iter().step_by(every) {
        println!(
            "  donor {}  ->  target {}   offset {:>+8.3} s   residual {:>+6.1} ms   r {:.2}",
            hms(p.donor_time),
            hms(p.target_time),
            p.offset,
            p.segment_residual * 1000.0,
            p.r
        );
    }
    let line = |label: &str, s: &analyze::ResidualStats| {
        println!(
            "  {label:<10} median {:>6.1} ms   p95 {:>6.1} ms   {:>3.0}% within tolerance",
            s.median_abs_ms,
            s.p95_abs_ms,
            s.within_tolerance * 100.0
        )
    };
    println!(
        "\nfit: speed {}  offset {:+.3} s  ({} probes, {} confident)",
        a.speed.describe(),
        a.offset,
        a.stats.probes,
        a.stats.confident
    );
    line("linear", &a.linear_stats);
    if a.segments.len() > 1 {
        line("segmented", &a.stats);
    }
    if a.segments.len() > 1 {
        println!("\nsegments (offset steps):");
        for g in &a.segments {
            println!(
                "  {:>12.3} - {:>9.3} s  ({} - {})  offset {:+.3} s  ({} probes)",
                g.start,
                g.end,
                hms(g.start),
                hms(g.end),
                g.offset,
                g.probes
            );
        }
    }
    for w in &a.warnings {
        println!("warning: {w}");
    }
}

fn print_plan(p: &Plan, d: &probe::MediaInfo) {
    println!("\nplan:");
    println!("  add     donor {}", d.audio[p.donor_track].describe());
    println!(
        "  as      {} {}",
        p.language.as_deref().unwrap_or("und (set --lang)"),
        p.title.as_deref().map(|t| format!("\"{t}\"")).unwrap_or_default()
    );
    println!("  speed   {}", p.speed.describe());
    if p.segments.len() == 1 {
        println!("  delay   {:+.3} s", p.segments[0].offset);
    } else {
        for s in &p.segments {
            println!("  from {}  delay {:+.3} s", hms(s.start), s.offset);
        }
    }
    println!("  output  {}", p.output.display());
}

fn print_verification(v: &Verification) {
    println!("\nverification:");
    for c in &v.checks {
        println!("  [{}] {:<14} {}", if c.pass { " ok " } else { "FAIL" }, c.name, c.detail);
    }
    if !v.worst.is_empty() {
        println!("  worst probes:");
        for p in &v.worst {
            println!("    at {}  {:+.1} ms  (r {:.2})", hms(p.target_time), p.residual * 1000.0, p.r);
        }
    }
}
