//! `driftless` command-line interface and terminal UI.

mod mcp;
mod tui;

use anyhow::{Context, Result, bail};
use clap::{Args, Parser, Subcommand};
use driftless_core::analyze::{self, AnalyzeOptions};
use driftless_core::fit::DriftMode;
use driftless_core::pipeline::{self, MuxOptions};
use driftless_core::plan::{
    ALL_TRACKS, DefaultAudio, DonorOptions, Kind, MuxTweaks, Muxer, Source, TrackId, TrackNames, parse_list,
};
use driftless_core::verify::Verdict;
use driftless_core::{Analysis, Codec, Event, MediaInfo, Plan, PlanOptions, Progress, Rational, Tools, probe};
use driftless_core::{cache, report, verify};
use serde_json::json;
use std::io::{IsTerminal, Write};
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

const EXAMPLES: &str = "\
Examples:
  driftless film.mkv film.de.mp4                       add the German dub (output: film.ger.mkv next to it)
  driftless film.mkv de.mp4 fr.mkv -o film.multi.mkv   two donors into one file
  driftless film.mkv de.mp4 --codec eac3 --default     smaller E-AC3 track, played by default
  driftless film.mkv de.mp4 --add D1:a0 --add D1:s2    exactly these donor tracks (audio 0, subtitles 2)
  driftless analyze film.mkv de.mp4                    measure only, write nothing
  driftless batch Movies/ Movies-DE/ --dry-run         pair whole folders, show what would happen
  driftless                                            terminal UI

`driftless mux --help` lists every mux option.";

#[derive(Parser)]
#[command(
    name = "driftless",
    version = driftless_core::VERSION,
    about = "Add a dub from another release to a video, in sync, without re-encoding the video",
    long_about = "Add a dub from another release to a video, in sync, without re-encoding the video.\n\n\
                  With files and no subcommand it muxes (`driftless TARGET DONOR...` = `driftless mux ...`, \
                  every mux option works); with one file or none the terminal UI starts.",
    override_usage = "driftless [OPTIONS] TARGET DONOR... [MUX OPTIONS]\n       driftless [OPTIONS] [COMMAND]",
    after_help = EXAMPLES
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
    /// Measure offset and speed of each donor against the target (read-only); print the curves and the plan.
    Analyze {
        #[command(flatten)]
        common: Common,
        #[command(flatten)]
        track: TrackOpts,
        /// Print the full analysis and plan as JSON on stdout.
        #[arg(long)]
        json: bool,
    },
    /// Analyze, add donor tracks to a copy of the target, and verify the result.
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
        #[arg(long)]
        json: bool,
    },
    /// Pair targets with donors from folders (by S01E02 or film title), mux and verify each pair.
    /// Targets that already have the dub's language, or whose output exists, are skipped.
    Batch {
        /// Folder with the targets.
        targets: PathBuf,
        /// One or more folders with donors (D1, D2, ... in this order).
        #[arg(required = true, num_args = 1..)]
        donor_dirs: Vec<PathBuf>,
        /// Write outputs into this folder (default: next to each target).
        #[arg(long)]
        out_dir: Option<PathBuf>,
        /// Show the pairing and what would happen, without analyzing or writing anything.
        #[arg(long)]
        dry_run: bool,
        #[command(flatten)]
        an: AnalysisOpts,
        #[command(flatten)]
        track: TrackOpts,
        #[command(flatten)]
        out: OutputOpts,
    },
    /// Check that ffmpeg, ffprobe and the optional tools are installed, with download links for
    /// what is missing. Exit code 1 when something required is missing.
    Doctor {
        #[arg(long)]
        json: bool,
    },
    /// The envelope cache (decoded audio levels the analysis reuses; pruned automatically).
    Cache {
        #[command(subcommand)]
        action: CacheCmd,
    },
    /// Model Context Protocol server on stdin/stdout, so AI agents can probe, analyze, mux and verify
    /// (`claude mcp add driftless -- driftless mcp`; docs/agents.md).
    Mcp,
    /// Interactive terminal UI (the default with one file or none).
    Tui {
        /// The release whose video is kept, then one or more donors.
        files: Vec<PathBuf>,
    },
}

#[derive(Subcommand)]
enum CacheCmd {
    /// Delete every cached envelope.
    Clear {
        #[arg(long)]
        json: bool,
    },
}

#[derive(Args)]
struct Common {
    /// The release whose video is kept.
    target: PathBuf,
    /// One or more releases (or audio files) carrying dubs or subtitles.
    #[arg(required = true, num_args = 1..)]
    donors: Vec<PathBuf>,
    #[command(flatten)]
    an: AnalysisOpts,
}

#[derive(Args)]
struct AnalysisOpts {
    /// Target audio track used as reference (0-based among audio tracks).
    #[arg(long)]
    target_track: Option<usize>,
    /// Donor audio track used for analysis (default: same language as the target reference, else the dub).
    #[arg(long)]
    ref_track: Option<usize>,
    /// Force the donor speed factor, e.g. 1001/1000 or 25/24 (default: detect).
    #[arg(long, value_parser = parse_rational)]
    speed: Option<Rational>,
    /// Seconds between fine probes.
    #[arg(long, default_value_t = 10.0)]
    step: f64,
    /// Length of a fine probe's window (seconds).
    #[arg(long, default_value_t = 15.0)]
    window: f64,
    /// Do not read or write the envelope cache.
    #[arg(long)]
    no_cache: bool,
    /// How eagerly the offset is split into segments: 0 = one offset for the whole film, 0.5 = default,
    /// 1 = follow every change the measurements show. `0.3` for every donor or `D2=0.3`.
    #[arg(long, value_name = "[Dn=]0..1")]
    sensitivity: Vec<String>,
    /// Drift (an offset that changes slowly) inside a segment: auto (where it clearly fits), off, on.
    /// `off` for every donor or `D2=off`.
    #[arg(long, value_name = "[Dn=]auto|off|on")]
    drift: Vec<String>,
    /// Fewest measurements a segment needs.
    #[arg(long, default_value_t = 3)]
    min_segment_probes: usize,
    /// Shortest segment (seconds).
    #[arg(long, default_value_t = 30.0)]
    min_segment_length: f64,
    /// Correlation a measurement needs to count (0..1).
    #[arg(long, default_value_t = 0.25)]
    min_confidence: f64,
    /// One offset per donor (same as --sensitivity 0).
    #[arg(long)]
    linear: bool,
}

/// Which tracks go into the output and how the added ones are written.
#[derive(Args)]
struct TrackOpts {
    /// Output file (Matroska). Default: `<target>.<langs>.mkv` next to the target.
    #[arg(long, short)]
    output: Option<PathBuf>,
    /// Donor track to add, e.g. D1:a0 (audio 0 of the first donor) or D2:s1 (subtitles); repeatable.
    /// A donor without --add contributes its automatic pick: the first audio language the target lacks.
    #[arg(long, short = 'a', value_parser = parse_track)]
    add: Vec<TrackId>,
    /// Target audio tracks to keep: all, none, or a list like 0,2.
    #[arg(long, default_value = "all", value_parser = parse_keep)]
    keep_audio: Keep,
    /// Target subtitle tracks to keep: all, none, or a list like 0,2.
    #[arg(long, default_value = "all", value_parser = parse_keep)]
    keep_subs: Keep,
    /// Language (any ISO 639 form): `ger` for every added audio track, `D1:a0=ger` for one added
    /// track, `T:a0=eng` to retag a kept target track.
    #[arg(long)]
    lang: Vec<String>,
    /// Title: `German` for every added audio track, `D1:a0=German` or `T:a0=English (original)`.
    /// Default: the source title or language name.
    #[arg(long)]
    title: Vec<String>,
    /// Codec of added audio: auto (copy when no stretch/splice is needed, else flac), copy, flac, aac, ac3, eac3, opus.
    #[arg(long, default_value = "auto", value_parser = ["auto", "copy", "flac", "aac", "ac3", "eac3", "opus"])]
    codec: String,
    /// Bitrate for lossy codecs (default ~96k per channel).
    #[arg(long)]
    bitrate: Option<String>,
    /// Sample rate of a re-encoded track; 0 keeps the donor's.
    #[arg(long, default_value_t = 48_000)]
    sample_rate: u32,
    /// Make a track the default audio: no value = the first added audio track, or e.g. D1:a0, T:a1.
    #[arg(long, num_args = 0..=1, default_missing_value = "new")]
    default: Option<String>,
    /// Manual adjustment in ms on top of the measurement (positive delays): `40` for every donor or `D2=40`.
    #[arg(long, allow_negative_numbers = true)]
    nudge_ms: Vec<String>,
    /// Leave stretches without dub silent instead of filling them with the original audio.
    #[arg(long)]
    no_fill: bool,
    /// Muxer: auto (mkvmerge for Matroska targets when installed, else ffmpeg), ffmpeg, mkvmerge.
    #[arg(long, default_value = "auto", value_parser = ["auto", "ffmpeg", "mkvmerge"])]
    muxer: String,
    /// Extra nudge for one segment of a donor's plan: `D1:3=40` (segment 3 of donor 1, +40 ms).
    #[arg(long, allow_negative_numbers = true)]
    segment_nudge_ms: Vec<String>,
    /// ffmpeg -max_interleave_delta 0: wait for every stream when interleaving (fixes silent audio at
    /// stream joins; applied automatically when ffmpeg warns that it forced the interleaving).
    #[arg(long)]
    strict_interleave: bool,
    /// Leave out the target's chapters.
    #[arg(long)]
    no_chapters: bool,
    /// Leave out the target's attachments (fonts, cover images).
    #[arg(long)]
    no_attachments: bool,
    /// Output track order, per kind: these tracks first, e.g. D1:a0,T:a0,D1:s0; the rest follow in
    /// the default order (kept target tracks, then added ones).
    #[arg(long, value_delimiter = ',', value_parser = parse_any_track)]
    order: Vec<TrackId>,
}

#[derive(Clone)]
struct Keep(Option<Vec<usize>>);

fn parse_keep(s: &str) -> Result<Keep, String> {
    parse_list(s).map(Keep).ok_or_else(|| format!("expected all, none or a list like 0,2: {s}"))
}

fn parse_any_track(s: &str) -> Result<TrackId, String> {
    TrackId::parse(s).ok_or_else(|| format!("expected a track like T:a0, D1:a0 or D2:s1: {s}"))
}

fn parse_track(s: &str) -> Result<TrackId, String> {
    match TrackId::parse(s) {
        Some(t) if t.source != Source::Target => Ok(t),
        _ => Err(format!("expected a donor track like D1:a0 or D2:s1: {s}")),
    }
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

/// Where a command's results and progress go: the terminal, or an MCP job.
pub(crate) trait Out: Progress {
    /// Ends an in-place progress line.
    fn done(&self) {}
    /// A line of results (stdout on the terminal).
    fn line(&self, s: &str);
    /// `self` as a plain progress receiver (no trait upcasting before Rust 1.86).
    fn progress(&self) -> &dyn Progress;
}

impl Out for Term {
    fn done(&self) {
        Term::done(self)
    }
    fn line(&self, s: &str) {
        println!("{s}");
    }
    fn progress(&self) -> &dyn Progress {
        self
    }
}

/// `driftless TARGET DONOR... [options]` means `driftless mux ...`; a single file opens the TUI with it.
fn with_default_command(mut args: Vec<std::ffi::OsString>) -> Vec<std::ffi::OsString> {
    let first = args.iter().skip(1).position(|a| !matches!(a.to_str(), Some("-q" | "--quiet"))).map(|k| k + 1);
    let Some(k) = first else { return args };
    let a = args[k].to_string_lossy();
    // The subcommands as clap knows them, so a new one is never taken for a file.
    let command = <Cli as clap::CommandFactory>::command();
    if a.starts_with('-') || a == "help" || command.get_subcommands().any(|c| c.get_name() == a) {
        return args;
    }
    let cmd = if args.len() == k + 1 { "tui" } else { "mux" };
    args.insert(k, cmd.into());
    args
}

fn main() {
    let cli = Cli::parse_from(with_default_command(std::env::args_os().collect()));
    let cmd = cli.cmd.unwrap_or(Cmd::Tui { files: vec![] });
    if let Cmd::Mcp = cmd {
        if let Err(e) = mcp::serve() {
            eprintln!("error: {e:#}");
            std::process::exit(1);
        }
        return;
    }
    if let Cmd::Tui { files } = cmd {
        if let Err(e) = tui::run(files) {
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

fn analyze_opts(c: &AnalysisOpts, t: &TrackOpts, donor: usize) -> Result<AnalyzeOptions> {
    // The first added audio track of this donor is the one edit steps are cut quietly for.
    let dub = t.add.iter().find(|x| x.source == Source::Donor(donor) && x.kind == Kind::Audio).map(|x| x.order);
    let mut seg = analyze::SegmentOptions {
        min_probes: c.min_segment_probes.max(1),
        min_length: c.min_segment_length.max(0.0),
        ..Default::default()
    };
    if c.linear {
        seg.sensitivity = 0.0;
    }
    if let Some(v) = per_donor(&c.sensitivity, donor, "--sensitivity")? {
        seg.sensitivity = v
            .parse::<f64>()
            .ok()
            .filter(|x| (0.0..=1.0).contains(x))
            .with_context(|| format!("--sensitivity {v}: a number from 0 to 1"))?;
    }
    if let Some(v) = per_donor(&c.drift, donor, "--drift")? {
        seg.drift = match v.to_ascii_lowercase().as_str() {
            "auto" => DriftMode::Auto,
            "off" => DriftMode::Off,
            "on" => DriftMode::On,
            _ => bail!("--drift {v}: auto, off or on"),
        };
    }
    if !(0.0..=1.0).contains(&c.min_confidence) {
        bail!("--min-confidence {}: a correlation from 0 to 1", c.min_confidence);
    }
    if c.step < 1.0 || c.window < 2.0 {
        bail!("--step needs at least 1 s and --window at least 2 s");
    }
    Ok(AnalyzeOptions {
        target_track: c.target_track,
        dub_track: dub,
        ref_track: c.ref_track,
        force_speed: c.speed,
        probe_step: c.step,
        probe_window: c.window,
        min_r: c.min_confidence,
        seg,
        cache_dir: if c.no_cache { None } else { cache::dir() },
        ..AnalyzeOptions::default()
    })
}

/// The value for donor `i` (0-based) from `value` / `Dn=value` entries; a keyed entry wins.
fn per_donor<'a>(entries: &'a [String], i: usize, flag: &str) -> Result<Option<&'a str>> {
    let mut plain = None;
    let mut mine = None;
    for e in entries {
        match keyed(e) {
            (None, v) => plain = Some(v),
            (Some(k), v) => {
                let n = k.trim_start_matches(['D', 'd']).parse::<usize>().ok().filter(|n| *n >= 1);
                match n {
                    Some(n) if n == i + 1 => mine = Some(v),
                    Some(_) => {}
                    None => bail!("{flag} {e}: expected a value or Dn=value"),
                }
            }
        }
    }
    Ok(mine.or(plain))
}

/// `value` or `KEY=value`; returns (key, value).
fn keyed(s: &str) -> (Option<&str>, &str) {
    match s.split_once('=') {
        Some((k, v)) => (Some(k.trim()), v.trim()),
        None => (None, s.trim()),
    }
}

fn plan_opts(n_donors: usize, t: &TrackOpts, tools: &Tools) -> Result<PlanOptions> {
    let mut donors: Vec<DonorOptions> = (0..n_donors)
        .map(|i| {
            let mine: Vec<&TrackId> = t.add.iter().filter(|x| x.source == Source::Donor(i)).collect();
            DonorOptions {
                audio: if mine.is_empty() {
                    None
                } else {
                    Some(mine.iter().filter(|x| x.kind == Kind::Audio).map(|x| x.order).collect())
                },
                subs: mine.iter().filter(|x| x.kind == Kind::Subtitle).map(|x| x.order).collect(),
                names: vec![],
                nudge: 0.0,
                segment_nudges: vec![],
                linear: false,
            }
        })
        .collect();
    if let Some(bad) = t.add.iter().find(|x| matches!(x.source, Source::Donor(i) if i >= n_donors)) {
        bail!("--add {}: there are only {n_donors} donor(s)", bad.label());
    }
    for n in &t.nudge_ms {
        let (k, v) = keyed(n);
        let ms: f64 = v.parse().map_err(|_| anyhow::anyhow!("--nudge-ms {n}: not a number"))?;
        match k {
            None => donors.iter_mut().for_each(|d| d.nudge = ms / 1000.0),
            Some(k) => {
                let i = k.trim_start_matches(['D', 'd']).parse::<usize>().ok().and_then(|i| i.checked_sub(1));
                match i.and_then(|i| donors.get_mut(i)) {
                    Some(d) => d.nudge = ms / 1000.0,
                    None => bail!("--nudge-ms {n}: no donor {k}"),
                }
            }
        }
    }
    // Language and title: keyed entries for one track, a plain value for every added audio track.
    let mut target_names: Vec<(Kind, usize, TrackNames)> = Vec::new();
    for (list, is_lang) in [(&t.lang, true), (&t.title, false)] {
        for e in list {
            let (k, v) = keyed(e);
            let ids: Vec<TrackId> = match k {
                Some(k) => {
                    vec![TrackId::parse(k).ok_or_else(|| anyhow::anyhow!("{e}: expected e.g. D1:a0=… or T:a0=…"))?]
                }
                None => (0..n_donors).map(|i| TrackId::new(Source::Donor(i), Kind::Audio, ALL_TRACKS)).collect(),
            };
            for id in ids {
                if id.source == Source::Target {
                    let entry = match target_names.iter_mut().find(|n| n.0 == id.kind && n.1 == id.order) {
                        Some(x) => x,
                        None => {
                            target_names.push((id.kind, id.order, TrackNames::default()));
                            target_names.last_mut().unwrap()
                        }
                    };
                    if is_lang {
                        entry.2.language = Some(v.to_string())
                    } else {
                        entry.2.title = Some(v.to_string())
                    }
                    continue;
                }
                let Source::Donor(i) = id.source else { continue };
                let Some(d) = donors.get_mut(i) else { bail!("{e}: no donor {}", i + 1) };
                let entry = match d.names.iter_mut().find(|n| n.0 == id.kind && n.1 == id.order) {
                    Some(x) => x,
                    None => {
                        d.names.push((id.kind, id.order, TrackNames::default()));
                        d.names.last_mut().unwrap()
                    }
                };
                if is_lang { entry.2.language = Some(v.to_string()) } else { entry.2.title = Some(v.to_string()) }
            }
        }
    }
    for e in &t.segment_nudge_ms {
        let (k, v) = keyed(e);
        let bad = || anyhow::anyhow!("--segment-nudge-ms {e}: expected e.g. D1:3=40 (donor 1, segment 3, +40 ms)");
        let (d, seg) = k.and_then(|k| k.split_once(':')).ok_or_else(bad)?;
        let i =
            d.trim_start_matches(['D', 'd']).parse::<usize>().ok().and_then(|i| i.checked_sub(1)).ok_or_else(bad)?;
        let seg = seg.parse::<usize>().ok().and_then(|x| x.checked_sub(1)).ok_or_else(bad)?;
        let ms: f64 = v.parse().map_err(|_| bad())?;
        let Some(d) = donors.get_mut(i) else { bail!("--segment-nudge-ms {e}: no donor {}", i + 1) };
        if d.segment_nudges.len() <= seg {
            d.segment_nudges.resize(seg + 1, 0.0);
        }
        d.segment_nudges[seg] = ms / 1000.0;
    }
    let default_audio = match t.default.as_deref() {
        None => DefaultAudio::Keep,
        Some("new") => DefaultAudio::FirstAdded,
        Some(s) => DefaultAudio::Track(
            TrackId::parse(s).ok_or_else(|| anyhow::anyhow!("--default {s}: expected e.g. D1:a0 or T:a1"))?,
        ),
    };
    Ok(PlanOptions {
        output: t.output.clone(),
        target_audio: t.keep_audio.0.clone(),
        target_subs: t.keep_subs.0.clone(),
        donors,
        codec: Codec::parse(&t.codec),
        bitrate: t.bitrate.clone(),
        sample_rate: Some(t.sample_rate),
        default_audio,
        no_fill: t.no_fill,
        muxer: Muxer::parse(&t.muxer),
        mkvmerge_available: tools.mkvmerge.is_some(),
        target_names,
        tweaks: MuxTweaks {
            strict_interleave: t.strict_interleave,
            drop_chapters: t.no_chapters,
            drop_attachments: t.no_attachments,
        },
        order: t.order.clone(),
    })
}

fn build_plan(t: &MediaInfo, donors: &[(Analysis, MediaInfo)], o: PlanOptions) -> Result<Plan> {
    let pairs: Vec<(&Analysis, &MediaInfo)> = donors.iter().map(|(a, d)| (a, d)).collect();
    Plan::build(t, &pairs, &o)
}

/// Probe target and donors, analyze each donor against the target.
fn analyze_all(
    tools: &Tools,
    target: &std::path::Path,
    donors: &[PathBuf],
    an: &AnalysisOpts,
    tr: &TrackOpts,
    term: &dyn Out,
) -> Result<(MediaInfo, Vec<(Analysis, MediaInfo)>)> {
    let t = probe(tools, target)?;
    let mut out = Vec::new();
    for (i, path) in donors.iter().enumerate() {
        let d = probe(tools, path)?;
        if donors.len() > 1 {
            term.stage(&format!("donor {} of {}: {}", i + 1, donors.len(), d.name()));
        }
        let a = analyze::analyze(tools, &t, &d, &analyze_opts(an, tr, i)?, term.progress())?;
        out.push((a, d));
    }
    Ok((t, out))
}

fn print_analyses(term: &dyn Out, donors: &[(Analysis, MediaInfo)]) {
    for (i, (a, _)) in donors.iter().enumerate() {
        if donors.len() > 1 {
            term.line(&format!("== donor {} ==", i + 1));
        }
        term.line(&report::analysis_lines(a).join("\n"));
        term.line("");
    }
}

pub(crate) fn run(cmd: Cmd, term: &dyn Out) -> Result<i32> {
    if let Cmd::Doctor { json } = cmd {
        let checks = driftless_core::tools::check();
        if json {
            term.line(&serde_json::to_string_pretty(&checks)?);
        } else {
            for c in &checks {
                let mark = match (c.ok, c.required) {
                    (true, _) => "ok      ",
                    (false, true) => "MISSING ",
                    (false, false) => "optional",
                };
                term.line(&format!("{mark} {}", c.line()));
            }
        }
        return Ok(if checks.iter().any(|c| c.required && !c.ok) { 1 } else { 0 });
    }
    if let Cmd::Cache { action: CacheCmd::Clear { json } } = cmd {
        let removed = cache::dir().map(|d| cache::clear(&d)).unwrap_or_default();
        if json {
            term.line(&serde_json::to_string_pretty(&removed)?);
        } else {
            term.line(&format!("cache cleared: {} in {} files", report::size(removed.bytes), removed.files));
        }
        return Ok(0);
    }
    let uses_cache = match &cmd {
        Cmd::Analyze { common, .. } | Cmd::Mux { common, .. } => !common.an.no_cache,
        Cmd::Batch { an, dry_run, .. } => !an.no_cache && !dry_run,
        _ => true,
    };
    let r = run_tool(cmd, term);
    if uses_cache {
        if let Some(d) = cache::dir() {
            cache::prune(&d);
        }
    }
    r
}

fn run_tool(cmd: Cmd, term: &dyn Out) -> Result<i32> {
    let tools = Tools::locate()?;
    match cmd {
        Cmd::Analyze { common, track, json } => {
            let (t, donors) = analyze_all(&tools, &common.target, &common.donors, &common.an, &track, term)?;
            term.done();
            let plan = build_plan(&t, &donors, plan_opts(common.donors.len(), &track, &tools)?)?;
            let probes: Vec<MediaInfo> = donors.iter().map(|d| d.1.clone()).collect();
            if json {
                let analyses: Vec<&Analysis> = donors.iter().map(|d| &d.0).collect();
                term.line(&serde_json::to_string_pretty(&json!({ "analyses": analyses, "plan": plan }))?);
            } else {
                print_analyses(term, &donors);
                term.line(&report::plan_lines(&plan, &t, &probes).join("\n"));
            }
            Ok(0)
        }
        Cmd::Mux { common, track, out } => {
            let popts = plan_opts(common.donors.len(), &track, &tools)?;
            // Fail on an existing output before spending minutes on analysis.
            if let Some(o) = &popts.output {
                if o.exists() && !out.force {
                    bail!("{} exists (use --force to overwrite)", o.display());
                }
            }
            let mux_opts = MuxOptions {
                threshold_ms: out.threshold_ms,
                keep_failed: out.keep_failed,
                force: out.force,
                integrity: out.integrity,
                cache_dir: if common.an.no_cache { None } else { cache::dir() },
            };
            let (t, donors) = analyze_all(&tools, &common.target, &common.donors, &common.an, &track, term)?;
            let plan = build_plan(&t, &donors, popts)?;
            pipeline::check_output(&plan, out.force)?;
            term.done();
            let probes: Vec<MediaInfo> = donors.iter().map(|d| d.1.clone()).collect();
            print_analyses(term, &donors);
            term.line(&report::plan_lines(&plan, &t, &probes).join("\n"));
            let r = pipeline::mux_and_verify(&tools, &plan, &t, &probes, &mux_opts, term.progress())?;
            term.done();
            term.line("");
            term.line(&report::verification_lines(&r.verification).join("\n"));
            if let Some(path) = &out.report {
                let analyses: Vec<&Analysis> = donors.iter().map(|d| &d.0).collect();
                let body = json!({ "analyses": analyses, "plan": plan, "verification": r.verification });
                std::fs::write(path, serde_json::to_string_pretty(&body)?)?;
            }
            match (&r.file, r.verdict) {
                (Some(f), Verdict::Pass) => term.line(&format!("\nPASS  wrote {}", f.display())),
                (Some(f), Verdict::Unverified) => term.line(&format!(
                    "\nUNVERIFIED  wrote {}; the sync of a track could not be measured, check it by ear",
                    f.display()
                )),
                (Some(f), Verdict::Fail) => term.line(&format!("\nFAIL  verification failed; kept {}", f.display())),
                (None, _) => term.line("\nFAIL  verification failed; output removed (use --keep-failed to keep it)"),
            }
            Ok(r.verdict.exit_code())
        }
        Cmd::Verify { output, target, track, target_track, expect_ms, threshold_ms, json } => {
            let t = probe(&tools, &target)?;
            let o = probe(&tools, &output)?;
            let ref_track = analyze::pick_target_track(&t, target_track)?;
            let new = track.unwrap_or(o.audio.len().saturating_sub(1));
            let exp = verify::Expected {
                audio_tracks: o.audio.len(),
                sub_tracks: o.subtitles.len(),
                new_audio: vec![verify::ExpectedAudio {
                    label: format!("a{new}"),
                    output_track: new,
                    ref_track,
                    language: o.audio.get(new).and_then(|a| a.language.clone()),
                    offset: expect_ms / 1000.0,
                    extra: vec![],
                }],
                new_subs: vec![],
            };
            let v = verify::verify(&tools, &output, &t, &exp, threshold_ms, cache::dir().as_deref(), term.progress())?;
            term.done();
            if json {
                term.line(&serde_json::to_string_pretty(&v)?);
            } else {
                term.line(&report::verification_lines(&v).join("\n"));
                term.line(&format!("\n{}", v.verdict.word()));
            }
            Ok(v.verdict.exit_code())
        }
        Cmd::Batch { targets, donor_dirs, out_dir, dry_run, an, track, out } => {
            batch(&tools, &targets, &donor_dirs, out_dir.as_deref(), dry_run, &an, &track, &out, term)
        }
        Cmd::Tui { .. } | Cmd::Mcp | Cmd::Doctor { .. } | Cmd::Cache { .. } => unreachable!("handled above"),
    }
}

#[allow(clippy::too_many_arguments)]
fn batch(
    tools: &Tools,
    targets: &std::path::Path,
    donor_dirs: &[PathBuf],
    out_dir: Option<&std::path::Path>,
    dry_run: bool,
    an: &AnalysisOpts,
    track: &TrackOpts,
    out: &OutputOpts,
    term: &dyn Out,
) -> Result<i32> {
    use driftless_core::batch::{self, Outcome, RunOptions};
    if track.output.is_some() {
        bail!("batch writes one file per pair; use --out-dir instead of --output");
    }
    let (t_files, _) = batch::without_outputs(&batch::media_files(targets)?);
    let d_files: Vec<Vec<PathBuf>> =
        donor_dirs.iter().map(|d| batch::media_files(d)).collect::<std::io::Result<_>>()?;
    let (pairs, unpaired) = batch::pair(&t_files, &d_files);
    let opts = RunOptions {
        // The dub track per donor comes from the plan options (`--add`).
        analyze: analyze_opts(an, track, usize::MAX)?,
        plan: plan_opts(donor_dirs.len(), track, tools)?,
        mux: MuxOptions {
            threshold_ms: out.threshold_ms,
            keep_failed: out.keep_failed,
            force: out.force,
            integrity: out.integrity,
            cache_dir: if an.no_cache { None } else { cache::dir() },
        },
        out_dir: out_dir.map(PathBuf::from),
        dry_run,
    };
    let mut rows: Vec<(String, Outcome)> =
        unpaired.iter().map(|u| (report::name(&u.target), Outcome::unpaired(u))).collect();
    for (n, p) in pairs.iter().enumerate() {
        let name = report::name(&p.target);
        term.stage(&format!("[{}/{}] {name}", n + 1, pairs.len()));
        term.done();
        let o = match batch::run_pair(tools, p, &opts, term.progress()) {
            Ok(o) => o,
            Err(e) if term.cancelled() => return Err(e),
            Err(e) => Outcome::new(batch::Status::Error, format!("{e:#}")),
        };
        term.done();
        term.line(&format!("{:<9} {name}  {}", o.status.word(), o.detail));
        rows.push((name, o));
    }
    term.line("");
    term.line(&format!("{} pair(s), {} unpaired", pairs.len(), unpaired.len()));
    for (name, o) in &rows {
        term.line(&format!("  {:<9} {name}  {}", o.status.word(), o.detail));
    }
    if let Some(path) = &out.report {
        let body: Vec<_> =
            rows.iter().map(|(n, o)| json!({ "file": n, "status": o.status.word(), "detail": o.detail })).collect();
        std::fs::write(path, serde_json::to_string_pretty(&body)?)?;
    }
    Ok(batch::exit_code(rows.iter().map(|r| r.1.status)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn per_donor_values() {
        let v: Vec<String> = ["0.4", "D2=0.8"].iter().map(|s| s.to_string()).collect();
        assert_eq!(per_donor(&v, 0, "--x").unwrap(), Some("0.4"));
        assert_eq!(per_donor(&v, 1, "--x").unwrap(), Some("0.8"));
        assert_eq!(per_donor(&[], 0, "--x").unwrap(), None);
        assert!(per_donor(&["Dx=1".to_string()], 0, "--x").is_err());
    }

    fn expand(a: &[&str]) -> Vec<String> {
        with_default_command(a.iter().map(|s| (*s).into()).collect())
            .into_iter()
            .map(|s| s.to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn files_without_a_command_mux() {
        assert_eq!(expand(&["dl", "t.mkv", "d.mp4"]), ["dl", "mux", "t.mkv", "d.mp4"]);
        assert_eq!(
            expand(&["dl", "-q", "t.mkv", "d.mp4", "-o", "x.mkv"]),
            ["dl", "-q", "mux", "t.mkv", "d.mp4", "-o", "x.mkv"]
        );
        assert_eq!(expand(&["dl", "t.mkv"]), ["dl", "tui", "t.mkv"]);
        assert_eq!(expand(&["dl"]), ["dl"]);
        assert_eq!(expand(&["dl", "analyze", "t.mkv", "d.mp4"]), ["dl", "analyze", "t.mkv", "d.mp4"]);
        assert_eq!(expand(&["dl", "--help"]), ["dl", "--help"]);
        assert_eq!(expand(&["dl", "cache", "clear"]), ["dl", "cache", "clear"]);
        assert_eq!(expand(&["dl", "help"]), ["dl", "help"]);
        let cli = Cli::try_parse_from(expand(&["dl", "t.mkv", "d.mp4", "--codec", "eac3"])).unwrap();
        assert!(matches!(cli.cmd, Some(Cmd::Mux { .. })));
    }
}
