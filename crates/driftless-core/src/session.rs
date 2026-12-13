//! The interactive front ends' shared model: the chosen files and tracks, the three steps
//! (sources → analysis → output), the worker threads for probing, analysis and mux, and the spots to
//! check. The GUI and the TUI keep only their own view state (player, timeline, focus) on top of it,
//! so both offer the same choices with the same rules and wording.

use crate::analyze::{self, Analysis, AnalyzeOptions, GapKind, Probe, SegmentOptions};
use crate::batch::{self, Match, Outcome, Pair, RunOptions, Status};
use crate::pipeline::{self, MuxOptions, MuxResult};
use crate::plan::{DefaultAudio, DonorOptions, Kind, MuxTweaks, Muxer, Source as Src, TrackId, TrackNames};
use crate::probe::MediaInfo;
use crate::tools::Check;
use crate::verify::Verdict;
use crate::{Codec, Event, Plan, PlanOptions, Progress, Tools, decode, probe, report};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

pub const CODECS: [&str; 7] = ["auto", "copy", "flac", "aac", "ac3", "eac3", "opus"];
pub const MUXERS: [&str; 3] = ["auto", "ffmpeg", "mkvmerge"];

/// One entry of the audio format choice: what it becomes and how big the added audio gets.
#[derive(Clone, Debug, PartialEq)]
pub struct CodecChoice {
    pub name: &'static str,
    /// `auto (FLAC)`, `E-AC3 640k`, `copy`.
    pub label: String,
    /// Added audio over the film (`None` when a rate is unknown).
    pub bytes: Option<u64>,
    /// `false` when the plan refuses it (copy where the dub must be re-rendered).
    pub possible: bool,
}

impl CodecChoice {
    fn new(name: &'static str, p: &Plan, duration: f64) -> Self {
        let tracks: Vec<&crate::plan::NewAudio> = p.donors.iter().flat_map(|d| &d.audio).collect();
        let mut words: Vec<&str> = vec![];
        for a in &tracks {
            if !words.contains(&a.codec.word()) {
                words.push(a.codec.word());
            }
        }
        let label = if name == "auto" {
            if words.is_empty() { "auto".into() } else { format!("auto ({})", words.join(", ")) }
        } else {
            let mut rates: Vec<&str> = vec![];
            for r in tracks.iter().filter_map(|a| a.bitrate.as_deref()) {
                if !rates.contains(&r) {
                    rates.push(r);
                }
            }
            match (Codec::parse(name), rates.as_slice()) {
                (Some(c @ (Codec::Aac | Codec::Ac3 | Codec::Eac3 | Codec::Opus)), [r]) => format!("{} {r}", c.word()),
                (Some(c), _) => c.word().to_string(),
                (None, _) => name.to_string(),
            }
        };
        CodecChoice { name, label, bytes: p.added_audio_bytes(duration), possible: true }
    }

    /// `≈ 950 MB` (empty when unknown).
    pub fn size(&self) -> String {
        self.bytes.map(|b| format!("≈ {}", report::size(b))).unwrap_or_default()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Step {
    Sources,
    Analysis,
    Output,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Idle,
    Analyzing,
    Muxing,
    /// The folder batch runs its pairs one after another.
    Batch,
}

/// One film at a time (the three steps), or whole folders paired and run as a queue.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Single,
    Batch,
}

/// Where a queued target stands.
#[derive(Clone, Debug)]
pub enum RowState {
    Waiting,
    Running,
    Done(Outcome),
}

impl RowState {
    pub fn waiting(&self) -> bool {
        matches!(self, RowState::Waiting)
    }
    pub fn running(&self) -> bool {
        matches!(self, RowState::Running)
    }
    pub fn outcome(&self) -> Option<&Outcome> {
        match self {
            RowState::Done(o) => Some(o),
            _ => None,
        }
    }
}

/// A target of the batch: per donor folder the chosen file and how it was found (or why none).
#[derive(Clone, Debug)]
pub struct BatchRow {
    pub target: PathBuf,
    pub donors: Vec<Result<(PathBuf, Match), String>>,
    pub state: RowState,
}

impl BatchRow {
    pub fn name(&self) -> String {
        report::name(&self.target)
    }

    /// Every donor folder has a file for it.
    pub fn paired(&self) -> bool {
        !self.donors.is_empty() && self.donors.iter().all(|d| d.is_ok())
    }

    /// Why it is not paired: the first donor folder without a file.
    pub fn reason(&self) -> Option<String> {
        if self.donors.is_empty() {
            return Some("add a donor folder".into());
        }
        self.donors.iter().enumerate().find_map(|(i, d)| d.as_ref().err().map(|e| format!("D{}: {e}", i + 1)))
    }

    /// The weakest match among the donors (`Similar` asks for a look).
    pub fn weakest(&self) -> Option<Match> {
        self.donors.iter().filter_map(|d| d.as_ref().ok().map(|x| x.1)).max()
    }
}

/// The batch: folders chosen, and the queue paired from them (pairs first, in name order, then the
/// unpaired targets with the reason).
#[derive(Clone, Debug, Default)]
pub struct Folders {
    pub targets: Option<PathBuf>,
    pub donors: Vec<PathBuf>,
    /// `None`: each output next to its target.
    pub out_dir: Option<PathBuf>,
    pub rows: Vec<BatchRow>,
    /// Media files per donor folder, as last read (the choices for manual pairing).
    pub donor_files: Vec<Vec<PathBuf>>,
    /// Media files per folder (the target folder first), as last read.
    pub files: Vec<usize>,
    /// Earlier outputs in the target folder, left out of the targets.
    pub outputs_left_out: usize,
    /// A folder could not be read.
    pub error: Option<String>,
    /// Language and title of the dub added from each donor folder (empty: from the track).
    pub names: Vec<TrackNames>,
}

impl Folders {
    /// (waiting, done) among the paired rows.
    pub fn counts(&self) -> (usize, usize) {
        let paired = self.rows.iter().filter(|r| r.paired());
        let waiting = paired.clone().filter(|r| r.state.waiting()).count();
        let done = paired.filter(|r| r.state.outcome().is_some()).count();
        (waiting, done)
    }

    pub fn running(&self) -> Option<usize> {
        self.rows.iter().position(|r| r.state.running())
    }

    /// Donor folder `i`'s dub language and title, to edit.
    pub fn names_mut(&mut self, i: usize) -> &mut TrackNames {
        if self.names.len() <= i {
            self.names.resize(i + 1, TrackNames::default());
        }
        &mut self.names[i]
    }

    /// Donor folder `i`'s dub language and title as given (empty: from the track).
    pub fn names(&self, i: usize) -> TrackNames {
        self.names.get(i).map(TrackNames::cleaned).unwrap_or_default()
    }
}

/// The drift graph of a muxed batch pair's donor `k`: the analysis' deviations from one offset,
/// its levels, and the verification's deviations (should hug 0), all in ms.
pub fn outcome_drift(o: &Outcome, k: usize) -> Option<Drift> {
    let m = o.measured.as_ref()?;
    let a = m.analyses.get(k)?;
    let after = m.verification.tracks.get(k).map(|t| &t.probes[..]).unwrap_or(&[]);
    Some(Drift {
        before: a.probes.iter().filter(|x| x.confident).map(|x| (x.target_time, x.residual * 1000.0)).collect(),
        levels: a.segments.iter().map(|s| level_line(s.start, s.end, a.offset, |t| s.at(t))).collect(),
        after: after.iter().filter(|x| x.confident).map(|x| (x.target_time, x.residual * 1000.0)).collect(),
    })
}

/// A drift graph's range (ms): the central 80 % of the measurements, levels within a second, at
/// least ±40 ms around the middle.
pub fn drift_range(d: &Drift, with_levels: bool) -> (f64, f64) {
    let mut ys: Vec<f64> = d.before.iter().chain(&d.after).map(|p| p.1).collect();
    ys.sort_by(f64::total_cmp);
    if ys.is_empty() {
        return (-50.0, 50.0);
    }
    let mut lo = ys[(ys.len() as f64 * 0.10) as usize].min(0.0);
    let mut hi = ys[((ys.len() as f64 * 0.90) as usize).min(ys.len() - 1)].max(0.0);
    if with_levels {
        for v in d.levels.iter().flat_map(|l| [l.2, l.3]).filter(|v| v.abs() < 1000.0) {
            lo = lo.min(v);
            hi = hi.max(v);
        }
    }
    let mid = (lo + hi) / 2.0;
    let half = ((hi - lo) * 0.6).max(40.0);
    (mid - half, mid + half)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LogKind {
    Normal,
    Dim,
    Good,
    Warn,
    Bad,
}

/// Options remembered between runs.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub last_dir: Option<PathBuf>,
    pub codec: usize,
    pub muxer: usize,
    pub threshold_ms: f64,
    pub fill: bool,
    /// ffmpeg -max_interleave_delta 0 on every mux.
    pub strict_interleave: bool,
    /// Keep an output that failed verification as `*.FAILED.mkv` instead of deleting it.
    pub keep_failed: bool,
    /// How the analysis measures and splits (the defaults for every donor).
    pub analysis: AnalysisSettings,
    /// Optional installation checks the user dismissed (by name); they are not shown again.
    pub hidden_checks: Vec<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            last_dir: None,
            codec: 0,
            muxer: 0,
            threshold_ms: 40.0,
            fill: true,
            strict_interleave: false,
            keep_failed: false,
            analysis: AnalysisSettings::default(),
            hidden_checks: vec![],
        }
    }
}

/// Analysis settings: how segments are made (each donor may override them) and how the probes
/// are measured (changing those needs a new analysis).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AnalysisSettings {
    pub seg: SegmentOptions,
    /// Correlation a probe needs to count.
    pub min_confidence: f64,
    /// Seconds between probes and the probe window.
    pub probe_step: f64,
    pub probe_window: f64,
}

impl Default for AnalysisSettings {
    fn default() -> Self {
        let o = AnalyzeOptions::default();
        AnalysisSettings { seg: o.seg, min_confidence: o.min_r, probe_step: o.probe_step, probe_window: o.probe_window }
    }
}

impl AnalysisSettings {
    /// Analysis options with these probe settings and the segment settings `seg`.
    pub fn options(&self, seg: SegmentOptions) -> AnalyzeOptions {
        AnalyzeOptions {
            seg,
            min_r: self.min_confidence,
            probe_step: self.probe_step,
            probe_window: self.probe_window,
            ..AnalyzeOptions::default()
        }
    }

    /// The probe settings differ (a new analysis is needed).
    pub fn probes_differ(&self, o: &AnalysisSettings) -> bool {
        self.min_confidence != o.min_confidence
            || self.probe_step != o.probe_step
            || self.probe_window != o.probe_window
    }
}

/// A chosen file and its probe.
pub struct Source {
    pub path: PathBuf,
    pub info: Option<Result<MediaInfo, String>>,
}

impl Source {
    fn new(path: PathBuf) -> Self {
        Source { path, info: None }
    }

    pub fn ok(&self) -> Option<&MediaInfo> {
        self.info.as_ref().and_then(|r| r.as_ref().ok())
    }

    pub fn name(&self) -> String {
        self.path.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
    }
}

pub struct Donor {
    pub src: Source,
    /// Ticked audio and subtitle tracks (by order).
    pub audio: Vec<bool>,
    pub subs: Vec<bool>,
    pub nudge_ms: f64,
    /// Extra nudge per analysis segment (ms).
    pub segment_nudges_ms: Vec<f64>,
    /// Donor audio track the analysis correlates (`None`: automatic).
    pub ref_track: Option<usize>,
    /// Segment settings of this donor (`None`: the global ones).
    pub seg: Option<SegmentOptions>,
    pub analysis: Option<Analysis>,
    /// Language (ISO 639-2/B) and title chosen for an added track (`kind`, order); empty = default.
    pub names: Vec<(Kind, usize, TrackNames)>,
}

impl Donor {
    fn new(path: PathBuf) -> Self {
        Donor {
            src: Source::new(path),
            audio: vec![],
            subs: vec![],
            nudge_ms: 0.0,
            segment_nudges_ms: vec![],
            ref_track: None,
            seg: None,
            analysis: None,
            names: vec![],
        }
    }

    pub fn ticked(&self) -> bool {
        self.audio.iter().chain(&self.subs).any(|x| *x)
    }

    /// The analysis segment at target time `t` (when there are several).
    pub fn segment_at(&self, t: f64) -> Option<usize> {
        let a = self.analysis.as_ref().filter(|a| a.segments.len() > 1)?;
        Some(a.segments.iter().rposition(|s| s.start <= t).unwrap_or(0))
    }

    /// Add `ms` to the whole dub's nudge, or to one segment's.
    pub fn nudge(&mut self, segment: Option<usize>, ms: f64) {
        match segment {
            None => self.nudge_ms += ms,
            Some(k) => {
                if self.segment_nudges_ms.len() <= k {
                    self.segment_nudges_ms.resize(k + 1, 0.0);
                }
                self.segment_nudges_ms[k] += ms;
            }
        }
    }

    /// Reset the whole dub's nudge, or one segment's.
    pub fn reset_nudge(&mut self, segment: Option<usize>) {
        match segment {
            None => self.nudge_ms = 0.0,
            Some(k) => {
                if let Some(x) = self.segment_nudges_ms.get_mut(k) {
                    *x = 0.0;
                }
            }
        }
    }

    pub fn nudge_of(&self, segment: Option<usize>) -> f64 {
        match segment {
            None => self.nudge_ms,
            Some(k) => self.segment_nudges_ms.get(k).copied().unwrap_or(0.0),
        }
    }
}

/// The default audio track of the output, in front-end terms.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DefaultPick {
    /// Keep the target's flags.
    Keep,
    Target(usize),
    Donor(usize, usize),
}

/// A spot the analysis wants looked at.
#[derive(Clone, Debug)]
pub struct CheckItem {
    pub donor: usize,
    pub time: Option<f64>,
    pub title: String,
    pub detail: String,
    pub warn: bool,
}

impl CheckItem {
    /// Where to start looking: 10 s before the spot, so the moment is heard in context.
    pub fn start(&self) -> Option<f64> {
        self.time.map(|t| (t - 10.0).max(0.0))
    }
}

/// The drift viewer's data for one donor (see [`Session::drift`]).
#[derive(Clone, Debug, Default)]
pub struct Drift {
    pub before: Vec<(f64, f64)>,
    /// `(start, end, ms at start, ms at end)`: a sloped line where the segment drifts.
    pub levels: Vec<(f64, f64, f64, f64)>,
    pub after: Vec<(f64, f64)>,
}

/// A drift-graph level from `start` to `end`: the offset line `at` relative to `base`, in ms.
fn level_line(start: f64, end: f64, base: f64, at: impl Fn(f64) -> f64) -> (f64, f64, f64, f64) {
    (start, end, (at(start) - base) * 1000.0, (at(end) - base) * 1000.0)
}

/// What a front end may want to react to after [`Session::pump`].
#[derive(Clone, Debug, PartialEq)]
pub enum Update {
    /// The target's probe arrived (`Ok` or not).
    TargetProbed,
    DonorProbed(usize),
    /// Every analysis finished; the plan is rebuilt and the step is Analysis.
    AnalysisDone,
    Muxed,
    Failed {
        cancelled: bool,
    },
    BatchDone,
}

enum Msg {
    Event(Option<usize>, Event),
    Probed(Option<usize>, PathBuf, Result<MediaInfo, String>),
    Analyzed(usize, Box<Analysis>),
    /// New segments for donor `i` from job `generation`.
    Resegmented(usize, u64, Box<Analysis>),
    ResegmentFailed(usize, u64, String),
    AnalysisDone,
    Muxed(Box<MuxResult>),
    OutputProbed(PathBuf, Result<MediaInfo, String>),
    Failed(String),
    /// The installation check finished.
    Checks(Vec<Check>),
    /// The envelope cache was pruned: what it removed, what it holds now.
    CachePruned(crate::cache::Stats, crate::cache::Stats),
    /// Folder batch: row `k` changed state; the batch ended (cancelled or not).
    BatchRow(usize, RowState),
    BatchDone(bool),
}

/// Called after every worker message so the front end redraws (egui's request_repaint, a TUI's
/// wake-up).
pub type Waker = Arc<dyn Fn() + Send + Sync>;

/// Forwards core events to the front end's thread, tagged with the donor.
struct ChanProgress {
    tx: Sender<Msg>,
    wake: Waker,
    cancel: Arc<AtomicBool>,
    donor: Option<usize>,
}

impl ChanProgress {
    fn send(&self, m: Msg) {
        let _ = self.tx.send(m);
        (self.wake)();
    }

    fn with_donor(&self, donor: Option<usize>) -> ChanProgress {
        ChanProgress { tx: self.tx.clone(), wake: self.wake.clone(), cancel: self.cancel.clone(), donor }
    }
}

impl Progress for ChanProgress {
    fn event(&self, e: Event) {
        self.send(Msg::Event(self.donor, e));
    }
    fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }
}

pub struct Session {
    pub tools: Result<Tools, String>,
    pub settings: Settings,
    pub target: Option<Source>,
    pub target_audio: Vec<bool>,
    pub target_subs: Vec<bool>,
    pub donors: Vec<Donor>,
    pub step: Step,
    pub phase: Phase,
    pub stage: String,
    pub fraction: f64,
    /// Probes measured during the running analysis, per donor.
    pub live: Vec<(usize, Probe)>,
    pub verify_live: Vec<Probe>,
    pub plan: Option<Result<Plan, String>>,
    /// Session donor index of each `plan.donors[i]`.
    pub plan_donors: Vec<usize>,
    /// Per entry of [`CODECS`]: what the added audio would come to with that choice.
    pub codec_choices: Vec<CodecChoice>,
    pub result: Option<MuxResult>,
    /// Output path typed or chosen; empty = the plan's default.
    pub output: String,
    pub default_audio: DefaultPick,
    pub log: Vec<(LogKind, String)>,
    /// The written file's probe (before/after view).
    pub output_info: Option<Result<MediaInfo, String>>,
    /// When the running (or last) job started, and how long the last one took.
    pub job_start: Option<Instant>,
    pub last_job: Option<(String, Duration)>,
    /// Language/title for kept target tracks.
    pub target_names: Vec<(Kind, usize, TrackNames)>,
    pub drop_chapters: bool,
    pub drop_attachments: bool,
    /// Output track order set by the user: `(session donor or None for the target, kind, order)`,
    /// first in this order; empty = the default order.
    pub track_order: Vec<(Option<usize>, Kind, usize)>,
    /// Target audio track the analysis uses as reference (`None`: automatic).
    pub target_ref: Option<usize>,
    /// Donor whose offsets the measurement lane shows.
    pub focus_donor: usize,
    pub mode: Mode,
    pub folders: Folders,
    /// The installation check ([`Session::run_checks`]); empty until it has run.
    pub install: Vec<Check>,
    /// Bytes in the envelope cache; `None` until measured, or when there is no cache folder.
    pub cache_size: Option<u64>,
    /// Per donor: the latest re-segmentation job, and whether one is running / wanted again.
    reseg: Vec<(u64, bool, bool)>,
    cancel: Arc<AtomicBool>,
    wake: Waker,
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
}

impl Session {
    pub fn new(tools: Result<Tools, String>, settings: Settings, wake: Waker) -> Self {
        let (tx, rx) = channel();
        let mut s = Session {
            tools,
            settings,
            target: None,
            target_audio: vec![],
            target_subs: vec![],
            donors: vec![],
            step: Step::Sources,
            phase: Phase::Idle,
            stage: String::new(),
            fraction: 0.0,
            live: vec![],
            verify_live: vec![],
            plan: None,
            plan_donors: vec![],
            codec_choices: vec![],
            result: None,
            output: String::new(),
            default_audio: DefaultPick::Keep,
            log: vec![],
            output_info: None,
            job_start: None,
            last_job: None,
            target_names: vec![],
            drop_chapters: false,
            drop_attachments: false,
            track_order: vec![],
            target_ref: None,
            focus_donor: 0,
            mode: Mode::Single,
            folders: Folders::default(),
            install: vec![],
            cache_size: None,
            reseg: vec![],
            cancel: Arc::new(AtomicBool::new(false)),
            wake,
            tx,
            rx,
        };
        match &s.tools {
            Ok(t) => {
                let mkv = t.mkvmerge.as_ref().map(|p| format!(", mkvmerge {}", p.display())).unwrap_or_default();
                let line = format!("ffmpeg: {}{mkv}", t.ffmpeg.display());
                s.log(LogKind::Dim, line)
            }
            Err(e) => s.log(LogKind::Bad, e.clone()),
        }
        s
    }

    pub fn log(&mut self, kind: LogKind, s: String) {
        self.log.push((kind, s));
        if self.log.len() > 1500 {
            self.log.drain(..300);
        }
    }

    pub fn busy(&self) -> bool {
        self.phase != Phase::Idle
    }

    pub fn target_info(&self) -> Option<&MediaInfo> {
        self.target.as_ref().and_then(|t| t.ok())
    }

    pub fn duration(&self) -> f64 {
        self.target_info().map(|t| t.duration).unwrap_or(0.0)
    }

    pub fn codec_name(&self) -> &'static str {
        CODECS[self.settings.codec.min(CODECS.len() - 1)]
    }

    pub fn muxer_name(&self) -> &'static str {
        MUXERS[self.settings.muxer.min(MUXERS.len() - 1)]
    }

    // ---- sources ---------------------------------------------------------------------------

    /// Files from the command line or a drop: the first becomes the target when none is set, the
    /// rest donors.
    pub fn add_files(&mut self, files: Vec<PathBuf>) {
        for f in files {
            if self.target.is_none() {
                self.set_target(f);
            } else {
                self.add_donor(f);
            }
        }
    }

    pub fn set_target(&mut self, p: PathBuf) {
        self.remember_dir(&p);
        self.target = Some(Source::new(p.clone()));
        self.target_audio.clear();
        self.target_subs.clear();
        self.target_names.clear();
        self.track_order.clear();
        self.target_ref = None;
        self.invalidate_all();
        self.probe(None, p);
    }

    pub fn add_donor(&mut self, p: PathBuf) {
        self.remember_dir(&p);
        self.donors.push(Donor::new(p.clone()));
        let i = self.donors.len() - 1;
        self.invalidate_plan();
        self.step = Step::Sources;
        self.probe(Some(i), p);
    }

    pub fn remove_target(&mut self) {
        self.target = None;
        self.target_audio.clear();
        self.target_subs.clear();
        self.invalidate_all();
    }

    pub fn remove_donor(&mut self, i: usize) {
        if i < self.donors.len() {
            self.donors.remove(i);
            self.focus_donor = 0;
            // Session donor indices shift.
            self.track_order.clear();
            self.invalidate_plan();
            self.step = Step::Sources;
        }
    }

    /// Move an output track (`donor`: session donor index, `None` for the target) by `delta`
    /// places among the output tracks of its kind; false when there is no plan or it cannot move.
    pub fn move_track(&mut self, donor: Option<usize>, kind: Kind, track: usize, delta: isize) -> bool {
        let Some(pos) = self.output_position(donor, kind, track) else { return false };
        match pos.checked_add_signed(delta) {
            Some(to) => self.place_track(donor, kind, track, to),
            None => false,
        }
    }

    /// Position of an output track among the plan's tracks of its kind.
    pub fn output_position(&self, donor: Option<usize>, kind: Kind, track: usize) -> Option<usize> {
        let plan = self.plan_ok()?;
        plan.order(kind).iter().position(|t| self.track_key(t) == (donor, kind, track))
    }

    fn track_key(&self, t: &TrackId) -> (Option<usize>, Kind, usize) {
        match t.source {
            Src::Target => (None, t.kind, t.order),
            Src::Donor(k) => (Some(self.plan_donors[k]), t.kind, t.order),
        }
    }

    /// Put an output track at position `to` among the output tracks of its kind (the others
    /// close up around it); false when there is no plan, `to` is out of range or nothing changes.
    pub fn place_track(&mut self, donor: Option<usize>, kind: Kind, track: usize, to: usize) -> bool {
        let Some(plan) = self.plan_ok() else { return false };
        let mut order = plan.order(kind);
        let Some(pos) = self.output_position(donor, kind, track) else { return false };
        if to >= order.len() || to == pos {
            return false;
        }
        let t = order.remove(pos);
        order.insert(to, t);
        let other = if kind == Kind::Audio { Kind::Subtitle } else { Kind::Audio };
        self.track_order = order.iter().chain(&plan.order(other)).map(|t| self.track_key(t)).collect();
        self.replan();
        true
    }

    /// Whether the output order differs from the default one.
    pub fn reordered(&self) -> bool {
        self.plan_ok().is_some_and(|p| p.reordered())
    }

    /// Back to the default output order.
    pub fn reset_track_order(&mut self) {
        self.track_order.clear();
        self.replan();
    }

    fn remember_dir(&mut self, p: &Path) {
        if let Some(dir) = p.parent().filter(|d| d.is_dir()) {
            self.settings.last_dir = Some(dir.to_path_buf());
        }
    }

    fn probe(&mut self, donor: Option<usize>, path: PathBuf) {
        let Ok(tools) = self.tools.clone() else { return };
        let (tx, wake) = (self.tx.clone(), self.wake.clone());
        std::thread::spawn(move || {
            let r = probe(&tools, &path).map_err(|e| format!("{e:#}"));
            let _ = tx.send(Msg::Probed(donor, path, r));
            wake();
        });
    }

    /// A new target or reference: every analysis is void.
    fn invalidate_all(&mut self) {
        for d in &mut self.donors {
            d.analysis = None;
        }
        self.invalidate_plan();
        self.step = Step::Sources;
    }

    fn invalidate_plan(&mut self) {
        self.output_info = None;
        self.plan = None;
        self.codec_choices.clear();
        self.plan_donors.clear();
        self.result = None;
        self.verify_live.clear();
    }

    /// Default ticks for a freshly probed file: every target track; per donor the first audio
    /// language the target lacks.
    fn default_ticks(&mut self, donor: Option<usize>) {
        match donor {
            None => {
                let Some(t) = self.target_info() else { return };
                let (a, s) = (t.audio.len(), t.subtitles.len());
                self.target_audio = vec![true; a];
                self.target_subs = vec![true; s];
            }
            Some(i) => {
                let target = self.target_info().cloned();
                let Some(d) = self.donors.get_mut(i) else { return };
                let Some(info) = d.src.ok() else { return };
                let pick = target.as_ref().and_then(|t| analyze::pick_dub_track(t, info, None).ok());
                d.audio = (0..info.audio.len()).map(|k| Some(k) == pick).collect();
                d.subs = vec![false; info.subtitles.len()];
            }
        }
    }

    // ---- analysis --------------------------------------------------------------------------

    /// Choose the target track the analysis measures against: every analysis is void.
    pub fn set_target_ref(&mut self, t: Option<usize>) {
        if self.target_ref != t {
            self.target_ref = t;
            self.invalidate_all();
        }
    }

    /// Choose a donor's analysis track: its analysis is void.
    pub fn set_donor_ref(&mut self, i: usize, t: Option<usize>) {
        if let Some(d) = self.donors.get_mut(i) {
            if d.ref_track != t {
                d.ref_track = t;
                d.analysis = None;
                self.invalidate_plan();
                self.step = Step::Sources;
            }
        }
    }

    /// The target reference the analysis will use (or used).
    pub fn effective_target_ref(&self) -> Option<usize> {
        if let Some(t) = self.target_ref {
            return Some(t);
        }
        if let Some(a) = self.active_donors().iter().find_map(|&i| self.donors[i].analysis.as_ref()) {
            return Some(a.target.track);
        }
        let t = self.target_info()?;
        let d = self.active_donors().first().and_then(|&i| self.donors[i].src.ok())?;
        analyze::pick_reference_pair(t, d).ok()
    }

    /// The donor audio track the analysis will use (or used): pinned, measured, else one in the
    /// target reference's language, else the dub.
    pub fn effective_donor_ref(&self, i: usize) -> Option<usize> {
        let d = self.donors.get(i)?;
        let lang = self
            .effective_target_ref()
            .and_then(|k| self.target_info().and_then(|t| t.audio.get(k)).and_then(|a| a.language.clone()));
        d.ref_track.or_else(|| d.analysis.as_ref().map(|a| a.donor.track)).or_else(|| {
            let m = d.src.ok()?;
            lang.as_ref()
                .and_then(|l| m.audio.iter().find(|a| a.language.as_ref() == Some(l)).map(|a| a.order))
                .or_else(|| d.audio.iter().position(|x| *x))
        })
    }

    /// Donors that take part (probed, at least one track ticked).
    pub fn active_donors(&self) -> Vec<usize> {
        self.donors.iter().enumerate().filter(|(_, d)| d.src.ok().is_some() && d.ticked()).map(|(i, _)| i).collect()
    }

    pub fn can_analyze(&self) -> bool {
        !self.busy() && self.tools.is_ok() && self.target_info().is_some() && !self.active_donors().is_empty()
    }

    pub fn analyzed(&self) -> bool {
        let a = self.active_donors();
        !a.is_empty() && a.iter().all(|&i| self.donors[i].analysis.is_some())
    }

    pub fn start_analysis(&mut self) {
        if !self.can_analyze() {
            return;
        }
        let (Ok(tools), Some(t)) = (self.tools.clone(), self.target_info().cloned()) else { return };
        let jobs: Vec<(usize, MediaInfo, AnalyzeOptions)> = self
            .active_donors()
            .into_iter()
            .filter(|&i| self.donors[i].analysis.is_none())
            .map(|i| {
                let d = &self.donors[i];
                let dub = d.audio.iter().position(|x| *x);
                let opts = AnalyzeOptions {
                    dub_track: dub,
                    target_track: self.target_ref,
                    ref_track: d.ref_track,
                    ..self.settings.analysis.options(self.donor_seg(i))
                };
                (i, d.src.ok().unwrap().clone(), opts)
            })
            .collect();
        self.invalidate_plan();
        self.live.clear();
        self.phase = Phase::Analyzing;
        let base = self.progress();
        let n = jobs.len();
        std::thread::spawn(move || {
            for (k, (i, d, opts)) in jobs.into_iter().enumerate() {
                let p = base.with_donor(Some(i));
                if n > 1 {
                    p.stage(&format!("donor {} of {n}: {}", k + 1, d.name()));
                }
                match analyze::analyze(&tools, &t, &d, &opts, &p) {
                    Ok(a) => p.send(Msg::Analyzed(i, Box::new(a))),
                    Err(e) => return p.send(Msg::Failed(format!("{}: {e:#}", d.name()))),
                }
            }
            base.send(Msg::AnalysisDone);
        });
    }

    /// Segment settings donor `i` uses (its own or the global ones).
    pub fn donor_seg(&self, i: usize) -> SegmentOptions {
        self.donors.get(i).and_then(|d| d.seg).unwrap_or(self.settings.analysis.seg)
    }

    /// Set donor `i`'s own segment settings (`None`: follow the global ones) and make its segments
    /// again.
    pub fn set_donor_seg(&mut self, i: usize, seg: Option<SegmentOptions>) {
        let Some(d) = self.donors.get_mut(i) else { return };
        if d.seg != seg {
            let before = self.donor_seg(i);
            self.donors[i].seg = seg;
            if self.donor_seg(i) != before {
                self.resegment(i);
            }
        }
    }

    /// Change the analysis settings: new segment settings re-segment the donors that follow them;
    /// new probe settings void the analyses (a new analysis is needed).
    pub fn set_analysis_settings(&mut self, a: AnalysisSettings) {
        let old = self.settings.analysis;
        if old == a {
            return;
        }
        self.settings.analysis = a;
        if old.probes_differ(&a) {
            self.invalidate_all();
            return;
        }
        if old.seg != a.seg {
            for i in 0..self.donors.len() {
                if self.donors[i].seg.is_none() {
                    self.resegment(i);
                }
            }
        }
    }

    /// A re-segmentation is running.
    pub fn resegmenting(&self) -> bool {
        self.reseg.iter().any(|r| r.1)
    }

    /// Make donor `i`'s segments again from its probes with its current settings, in the
    /// background (one job per donor at a time; a change meanwhile runs again after it).
    fn resegment(&mut self, i: usize) {
        if self.busy() {
            return;
        }
        let (Ok(tools), Some(t)) = (self.tools.clone(), self.target_info().cloned()) else { return };
        let Some(d) = self.donors.get(i) else { return };
        let (Some(a), Some(info)) = (d.analysis.clone(), d.src.ok().cloned()) else { return };
        if self.reseg.len() <= i {
            self.reseg.resize(i + 1, (0, false, false));
        }
        if self.reseg[i].1 {
            self.reseg[i].2 = true;
            return;
        }
        self.reseg[i].0 += 1;
        self.reseg[i].1 = true;
        let generation = self.reseg[i].0;
        let opts = AnalyzeOptions {
            dub_track: Some(a.dub.track),
            target_track: Some(a.target.track),
            ref_track: Some(a.donor.track),
            ..self.settings.analysis.options(self.donor_seg(i))
        };
        self.stage = "updating segments".into();
        let p = self.progress();
        std::thread::spawn(move || {
            let silent = crate::progress::Silent;
            match analyze::resegment(&tools, &t, &info, &a, &opts, &silent) {
                Ok(a) => p.send(Msg::Resegmented(i, generation, Box::new(a))),
                Err(e) => p.send(Msg::ResegmentFailed(i, generation, format!("{e:#}"))),
            }
        });
    }

    /// Spots to look at, from every analysis: uncertain cut scenes first, then by time.
    pub fn checks(&self) -> Vec<CheckItem> {
        let mut v = Vec::new();
        for (i, d) in self.donors.iter().enumerate() {
            let Some(a) = &d.analysis else { continue };
            for g in a.gaps.iter().filter(|g| g.kind == GapKind::Cut) {
                if g.by_video {
                    v.push(CheckItem {
                        donor: i,
                        time: Some(g.start),
                        title: format!("Cut scene at {}, placed by the picture", report::hms(g.start)),
                        detail: format!("Original audio fills {:.0} s.", g.end - g.start),
                        warn: false,
                    });
                } else if g.uncertainty > 0.5 {
                    v.push(CheckItem {
                        donor: i,
                        time: Some(g.start),
                        title: format!(
                            "Cut scene near {}, placed to ±{:.0} s",
                            report::hms(g.start + g.uncertainty),
                            g.uncertainty
                        ),
                        detail: format!("Original audio fills {:.0} s. Play it to judge.", g.end - g.start),
                        warn: true,
                    });
                }
            }
            for (k, s) in a.segments.iter().enumerate() {
                let len = s.end - s.start;
                if a.segments.len() > 1 && (s.probes < 8 || len < 120.0) {
                    let neighbour = a.segments.get(k.wrapping_sub(1)).or(a.segments.get(k + 1)).map(|n| n.offset);
                    let diff =
                        neighbour.map(|o| format!(", offset {:+.0} ms from the one before", (s.offset - o) * 1000.0));
                    v.push(CheckItem {
                        donor: i,
                        time: Some(s.start),
                        title: format!("Short segment {} – {}", report::hms(s.start), report::hms(s.end)),
                        detail: format!("{} measurements{}", s.probes, diff.unwrap_or_default()),
                        warn: false,
                    });
                }
            }
        }
        v.sort_by(|a, b| b.warn.cmp(&a.warn).then(a.time.unwrap_or(0.0).total_cmp(&b.time.unwrap_or(0.0))));
        v
    }

    // ---- plan ------------------------------------------------------------------------------

    fn plan_options(&self) -> (PlanOptions, Vec<usize>) {
        let used: Vec<usize> =
            self.active_donors().into_iter().filter(|&i| self.donors[i].analysis.is_some()).collect();
        let pick = |v: &[bool]| -> Vec<usize> { v.iter().enumerate().filter(|(_, x)| **x).map(|(k, _)| k).collect() };
        let names = |v: &[(Kind, usize, TrackNames)]| -> Vec<(Kind, usize, TrackNames)> {
            v.iter().map(|n| (n.0, n.1, n.2.cleaned())).collect()
        };
        let donors = used
            .iter()
            .map(|&i| {
                let d = &self.donors[i];
                DonorOptions {
                    audio: Some(pick(&d.audio)),
                    subs: pick(&d.subs),
                    names: names(&d.names),
                    nudge: d.nudge_ms / 1000.0,
                    segment_nudges: d.segment_nudges_ms.iter().map(|x| x / 1000.0).collect(),
                    linear: false,
                }
            })
            .collect();
        let default_audio = match self.default_audio {
            DefaultPick::Keep => DefaultAudio::Keep,
            DefaultPick::Target(t) => DefaultAudio::Track(TrackId::new(Src::Target, Kind::Audio, t)),
            DefaultPick::Donor(i, t) => match used.iter().position(|&u| u == i) {
                Some(k) => DefaultAudio::Track(TrackId::new(Src::Donor(k), Kind::Audio, t)),
                None => DefaultAudio::Keep,
            },
        };
        let mkvmerge = self.tools.as_ref().is_ok_and(|t| t.mkvmerge.is_some());
        let o = PlanOptions {
            output: Some(self.output.trim()).filter(|s| !s.is_empty()).map(PathBuf::from),
            target_audio: Some(pick(&self.target_audio)),
            target_subs: Some(pick(&self.target_subs)),
            donors,
            codec: Codec::parse(self.codec_name()),
            bitrate: None,
            sample_rate: None,
            default_audio,
            no_fill: !self.settings.fill,
            muxer: Muxer::parse(self.muxer_name()),
            mkvmerge_available: mkvmerge,
            target_names: names(&self.target_names),
            // Only tracks that are in the output (ticked, from an analyzed donor).
            order: self
                .track_order
                .iter()
                .filter_map(|&(d, kind, k)| {
                    let (src, ticks) = match d {
                        None => (Src::Target, if kind == Kind::Audio { &self.target_audio } else { &self.target_subs }),
                        Some(i) => {
                            let d = &self.donors[i];
                            (
                                Src::Donor(used.iter().position(|&u| u == i)?),
                                if kind == Kind::Audio { &d.audio } else { &d.subs },
                            )
                        }
                    };
                    ticks.get(k).copied().unwrap_or(false).then_some(TrackId::new(src, kind, k))
                })
                .collect(),
            tweaks: MuxTweaks {
                strict_interleave: self.settings.strict_interleave,
                drop_chapters: self.drop_chapters,
                drop_attachments: self.drop_attachments,
            },
        };
        (o, used)
    }

    /// Rebuild the plan from the analyses and the current choices (cheap; after every edit).
    pub fn replan(&mut self) {
        self.result = None;
        self.output_info = None;
        self.verify_live.clear();
        let Some(t) = self.target_info().cloned() else { return };
        if !self.analyzed() {
            self.plan = None;
            self.codec_choices.clear();
            self.plan_donors.clear();
            return;
        }
        let (o, used) = self.plan_options();
        let pairs: Vec<(&Analysis, &MediaInfo)> = used
            .iter()
            .map(|&i| (self.donors[i].analysis.as_ref().unwrap(), self.donors[i].src.ok().unwrap()))
            .collect();
        self.codec_choices = CODECS
            .iter()
            .map(|name| {
                let o = PlanOptions { codec: Codec::parse(name), ..o.clone() };
                match Plan::build(&t, &pairs, &o) {
                    Ok(p) => CodecChoice::new(name, &p, t.duration),
                    Err(_) => CodecChoice { name, label: name.to_string(), bytes: None, possible: false },
                }
            })
            .collect();
        self.plan = Some(Plan::build(&t, &pairs, &o).map_err(|e| format!("{e:#}")));
        self.plan_donors = used;
    }

    pub fn plan_ok(&self) -> Option<&Plan> {
        self.plan.as_ref().and_then(|p| p.as_ref().ok())
    }

    /// The plan's entry for session donor `i`.
    pub fn donor_plan(&self, i: usize) -> Option<&crate::plan::DonorPlan> {
        let k = self.plan_donors.iter().position(|&x| x == i)?;
        self.plan_ok()?.donors.get(k)
    }

    /// What the drift viewer shows for session donor `i`: each confident probe's deviation from one
    /// offset (ms), the planned levels `(start, end, ms)` (from the plan when there is one, so nudges
    /// move them at once), and after a mux the verification's deviations (should hug 0).
    pub fn drift(&self, i: usize) -> Drift {
        let analysis = self.donors.get(i).and_then(|d| d.analysis.as_ref());
        let plan = self.donor_plan(i);
        let (before, levels) = match analysis {
            Some(a) => (
                a.probes.iter().filter(|x| x.confident).map(|x| (x.target_time, x.residual * 1000.0)).collect(),
                match plan {
                    Some(dp) if dp.segments.len() == a.segments.len() => dp
                        .segments
                        .iter()
                        .zip(&a.segments)
                        .map(|(ps, s)| level_line(s.start, s.end, a.offset, |t| ps.at(t)))
                        .collect(),
                    Some(dp) => {
                        let end = a.segments.last().map(|s| s.end).unwrap_or(0.0);
                        let ends: Vec<f64> = dp.segments.iter().skip(1).map(|s| s.start).chain([end]).collect();
                        dp.segments
                            .iter()
                            .zip(ends)
                            .map(|(ps, e)| level_line(ps.start, e, a.offset, |t| ps.at(t)))
                            .collect()
                    }
                    None => a.segments.iter().map(|s| level_line(s.start, s.end, a.offset, |t| s.at(t))).collect(),
                },
            ),
            None => (
                self.live
                    .iter()
                    .filter(|(d, x)| *d == i && x.confident)
                    .map(|(_, x)| (x.target_time, x.residual * 1000.0))
                    .collect(),
                vec![],
            ),
        };
        let after =
            self.verify_live.iter().filter(|x| x.confident).map(|x| (x.target_time, x.residual * 1000.0)).collect();
        Drift { before, levels, after }
    }

    /// The drift viewer's range (ms) fitted to the central 80 % of the measurements, so edit steps
    /// stay visible next to outliers and a short level far away (Southpaw's credits are 6 % of the
    /// probes, 6.8 s off); planned levels within a second stay in view, so a nudge is seen to move.
    pub fn drift_fit(&self, i: usize) -> (f64, f64) {
        drift_range(&self.drift(i), self.donor_plan(i).is_some())
    }

    /// What lies at target time `t` for each analyzed donor: an offset or a stretch of original audio.
    pub fn describe_at(&self, t: f64) -> Vec<(usize, String)> {
        let mut v = Vec::new();
        for i in self.active_donors() {
            let Some(a) = &self.donors[i].analysis else { continue };
            if let Some(g) = a.gaps.iter().find(|g| t >= g.start && t < g.end) {
                let kind = match g.kind {
                    GapKind::Lead => "before the dub starts",
                    GapKind::Cut => "scene the donor lacks",
                    GapKind::Tail => "after the dub ends",
                };
                v.push((i, format!("original audio ({kind})")));
            } else if let Some(seg) = a.segments.iter().find(|x| t >= x.start && t < x.end) {
                v.push((i, format!("offset {:+.3} s", seg.at(t))));
            }
        }
        v
    }

    // ---- mux -------------------------------------------------------------------------------

    pub fn can_mux(&self) -> bool {
        !self.busy() && !self.resegmenting() && self.plan_ok().is_some()
    }

    /// The output file exists already (the front end asks before replacing it).
    pub fn output_exists(&self) -> bool {
        self.plan_ok().is_some_and(|p| p.output.exists())
    }

    pub fn start_mux(&mut self, force: bool) {
        if !self.can_mux() {
            return;
        }
        let (Ok(tools), Some(plan), Some(t)) =
            (self.tools.clone(), self.plan_ok().cloned(), self.target_info().cloned())
        else {
            return;
        };
        let donors: Vec<MediaInfo> =
            self.plan_donors.iter().filter_map(|&i| self.donors[i].src.ok().cloned()).collect();
        let opts = MuxOptions {
            threshold_ms: self.settings.threshold_ms,
            keep_failed: self.settings.keep_failed,
            force,
            ..MuxOptions::default()
        };
        self.phase = Phase::Muxing;
        self.verify_live.clear();
        self.result = None;
        let p = self.progress();
        std::thread::spawn(move || {
            let msg = match pipeline::mux_and_verify(&tools, &plan, &t, &donors, &opts, &p) {
                Ok(r) => Msg::Muxed(Box::new(r)),
                Err(e) => Msg::Failed(format!("{e:#}")),
            };
            p.send(msg);
        });
    }

    /// Start over with a new film (keeps settings).
    pub fn reset(&mut self) {
        self.remove_target();
        self.donors.clear();
        self.output.clear();
        self.default_audio = DefaultPick::Keep;
        self.step = Step::Sources;
    }

    // ---- folder batch ----------------------------------------------------------------------

    pub fn set_batch_targets(&mut self, dir: PathBuf) {
        self.settings.last_dir = Some(dir.clone());
        self.folders.targets = Some(dir);
        self.pair_folders();
    }

    pub fn add_batch_donors(&mut self, dir: PathBuf) {
        self.settings.last_dir = Some(dir.clone());
        self.folders.donors.push(dir);
        self.pair_folders();
    }

    pub fn remove_batch_targets(&mut self) {
        self.folders.targets = None;
        self.pair_folders();
    }

    pub fn remove_batch_donors(&mut self, i: usize) {
        if i < self.folders.donors.len() {
            self.folders.donors.remove(i);
            if i < self.folders.names.len() {
                self.folders.names.remove(i);
            }
            self.pair_folders();
        }
    }

    /// Read the folders again and pair their files; every pair waits (again).
    pub fn pair_folders(&mut self) {
        if self.busy() {
            return;
        }
        let f = &mut self.folders;
        f.rows.clear();
        f.files.clear();
        f.donor_files.clear();
        f.outputs_left_out = 0;
        f.error = None;
        let Some(tdir) = &f.targets else { return };
        let read = |d: &PathBuf| batch::media_files(d).map_err(|e| format!("{}: {e}", d.display()));
        let lists = match std::iter::once(tdir).chain(&f.donors).map(read).collect::<Result<Vec<_>, String>>() {
            Ok(l) => l,
            Err(e) => {
                f.error = Some(e);
                return;
            }
        };
        f.files = lists.iter().map(Vec::len).collect();
        f.donor_files = lists[1..].to_vec();
        let (targets, left_out) = batch::without_outputs(&lists[0]);
        f.outputs_left_out = left_out;
        let rows: Vec<BatchRow> = batch::pair_slots(&targets, &lists[1..])
            .into_iter()
            .map(|(target, donors)| BatchRow { target, donors, state: RowState::Waiting })
            .collect();
        let (paired, unpaired): (Vec<BatchRow>, Vec<BatchRow>) = rows.into_iter().partition(|r| r.paired());
        f.rows = paired.into_iter().chain(unpaired).collect();
    }

    /// Choose row `row`'s file from donor folder `k` by hand (`None`: no file, the target is left
    /// out); the row waits again.
    pub fn set_row_donor(&mut self, row: usize, k: usize, file: Option<PathBuf>) {
        if self.busy() {
            return;
        }
        let Some(r) = self.folders.rows.get_mut(row) else { return };
        let Some(slot) = r.donors.get_mut(k) else { return };
        *slot = match file {
            Some(p) => Ok((p, Match::Manual)),
            None => Err("left out".into()),
        };
        r.state = RowState::Waiting;
    }

    /// Make `parent/Targets`, `parent/Donors` and `parent/Output` and use them.
    pub fn create_batch_layout(&mut self, parent: &Path) -> Result<(), String> {
        let (t, d, o) = (parent.join("Targets"), parent.join("Donors"), parent.join("Output"));
        for dir in [&t, &d, &o] {
            std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        }
        self.folders.donors.clear();
        self.folders.names.clear();
        self.folders.donors.push(d);
        self.folders.out_dir = Some(o);
        self.set_batch_targets(t);
        Ok(())
    }

    pub fn can_run_batch(&self) -> bool {
        !self.busy() && self.tools.is_ok() && !self.folders.donors.is_empty() && self.folders.counts().0 > 0
    }

    /// What every pair gets: the automatic dub per donor (named as chosen per donor folder), every
    /// target track kept, the audio format, muxer, gap filling and threshold from the settings;
    /// existing outputs are skipped.
    pub fn batch_options(&self) -> RunOptions {
        let mkvmerge = self.tools.as_ref().is_ok_and(|t| t.mkvmerge.is_some());
        let donors = (0..self.folders.donors.len())
            .map(|i| {
                let n = self.folders.names(i);
                DonorOptions {
                    names: if n.is_empty() { vec![] } else { vec![(Kind::Audio, crate::plan::ALL_TRACKS, n)] },
                    ..DonorOptions::default()
                }
            })
            .collect();
        RunOptions {
            analyze: self.settings.analysis.options(self.settings.analysis.seg),
            plan: PlanOptions {
                donors,
                // `copy` only works for dubs that need no stretch, splice or fill; automatic copies
                // those anyway and renders the rest.
                codec: Codec::parse(self.codec_name()).filter(|c| *c != Codec::Copy),
                no_fill: !self.settings.fill,
                muxer: Muxer::parse(self.muxer_name()),
                mkvmerge_available: mkvmerge,
                tweaks: MuxTweaks { strict_interleave: self.settings.strict_interleave, ..MuxTweaks::default() },
                ..PlanOptions::default()
            },
            mux: MuxOptions {
                threshold_ms: self.settings.threshold_ms,
                keep_failed: self.settings.keep_failed,
                ..MuxOptions::default()
            },
            out_dir: self.folders.out_dir.clone(),
            dry_run: false,
        }
    }

    /// Run every waiting pair, one after another; a failure does not stop the queue, a cancel does
    /// (the running pair waits again).
    pub fn start_batch(&mut self) {
        if !self.can_run_batch() {
            return;
        }
        let Ok(tools) = self.tools.clone() else { return };
        let jobs: Vec<(usize, Pair)> = self
            .folders
            .rows
            .iter()
            .enumerate()
            .filter(|(_, r)| r.paired() && r.state.waiting())
            .map(|(k, r)| {
                let (donors, how) = r.donors.iter().map(|d| d.clone().unwrap()).unzip();
                (k, Pair { key: String::new(), target: r.target.clone(), donors, how })
            })
            .collect();
        let opts = self.batch_options();
        let to = match &opts.out_dir {
            Some(d) => format!("outputs go to {}", d.display()),
            None => "outputs go next to each target".to_string(),
        };
        self.log(LogKind::Normal, format!("batch: {} pair(s), {to}", jobs.len()));
        self.phase = Phase::Batch;
        let p = self.progress();
        let n = jobs.len();
        std::thread::spawn(move || {
            for (done, (k, pair)) in jobs.into_iter().enumerate() {
                p.send(Msg::BatchRow(k, RowState::Running));
                p.stage(&format!("{} of {n}: {}", done + 1, report::name(&pair.target)));
                let r = batch::run_pair(&tools, &pair, &opts, &p);
                if p.cancelled() {
                    p.send(Msg::BatchRow(k, RowState::Waiting));
                    return p.send(Msg::BatchDone(true));
                }
                let o = r.unwrap_or_else(|e| Outcome::new(Status::Error, format!("{e:#}")));
                p.send(Msg::BatchRow(k, RowState::Done(o)));
            }
            p.send(Msg::BatchDone(false));
        });
    }

    // ---- jobs ------------------------------------------------------------------------------

    fn progress(&mut self) -> ChanProgress {
        self.cancel = Arc::new(AtomicBool::new(false));
        self.stage.clear();
        self.fraction = 0.0;
        self.job_start = Some(Instant::now());
        ChanProgress { tx: self.tx.clone(), wake: self.wake.clone(), cancel: self.cancel.clone(), donor: None }
    }

    pub fn cancel(&mut self) {
        if self.busy() && !self.cancel.swap(true, Ordering::Relaxed) {
            self.log(LogKind::Warn, "cancelling...".into());
        }
    }

    /// Prune the envelope cache, then check the installation, in the background
    /// ([`crate::tools::check`] plus the front end's `extra` checks); problems go to the log and to
    /// [`Session::notices`].
    pub fn run_checks(&self, extra: impl FnOnce() -> Vec<Check> + Send + 'static) {
        let (tx, wake) = (self.tx.clone(), self.wake.clone());
        std::thread::spawn(move || {
            if let Some(d) = crate::cache::dir() {
                let _ = tx.send(Msg::CachePruned(crate::cache::prune(&d), crate::cache::stats(&d)));
            }
            let mut v = crate::tools::check();
            v.extend(extra());
            let _ = tx.send(Msg::Checks(v));
            wake();
        });
    }

    /// Prune the envelope cache in the background (after a job wrote to it).
    fn prune_cache(&self) {
        let Some(d) = crate::cache::dir() else { return };
        let (tx, wake) = (self.tx.clone(), self.wake.clone());
        std::thread::spawn(move || {
            let _ = tx.send(Msg::CachePruned(crate::cache::prune(&d), crate::cache::stats(&d)));
            wake();
        });
    }

    /// Delete every envelope cache entry and log what was freed. Not while a job runs.
    pub fn clear_cache(&mut self) {
        let Some(d) = crate::cache::dir() else { return };
        if self.busy() {
            return;
        }
        let r = crate::cache::clear(&d);
        self.log(LogKind::Normal, format!("cache cleared: {} in {} files", report::size(r.bytes), r.files));
        self.cache_size = Some(crate::cache::stats(&d).bytes);
    }

    /// Failed checks to show: every missing requirement, and the optional ones not dismissed.
    pub fn notices(&self) -> impl Iterator<Item = &Check> {
        self.install.iter().filter(|c| !c.ok && (c.required || !self.settings.hidden_checks.contains(&c.name)))
    }

    /// Stop showing an optional check (remembered in the settings).
    pub fn hide_check(&mut self, name: &str) {
        if !self.settings.hidden_checks.iter().any(|n| n == name) {
            self.settings.hidden_checks.push(name.to_string());
        }
    }

    /// Drain worker messages; returns what changed.
    pub fn pump(&mut self) -> Vec<Update> {
        let mut v = Vec::new();
        while let Ok(m) = self.rx.try_recv() {
            v.extend(self.handle(m));
        }
        v
    }

    fn handle(&mut self, m: Msg) -> Option<Update> {
        match m {
            Msg::Event(_, Event::Stage(s)) => {
                self.log(LogKind::Normal, format!("• {s}"));
                self.stage = s;
                self.fraction = 0.0;
            }
            Msg::Event(_, Event::Fraction(f)) => self.fraction = f,
            Msg::Event(_, Event::Info(s)) => self.log(LogKind::Dim, format!("  {s}")),
            Msg::Event(_, Event::Probe(_)) if self.phase == Phase::Batch => {}
            Msg::Event(d, Event::Probe(p)) => {
                if self.phase == Phase::Muxing {
                    self.verify_live.push(p)
                } else if let Some(d) = d {
                    self.live.push((d, p))
                }
            }
            Msg::Probed(slot, path, r) => {
                let src = match slot {
                    None => self.target.as_mut(),
                    Some(i) => self.donors.get_mut(i).map(|d| &mut d.src),
                };
                // Ignore results for a file that has been replaced since.
                let src = src.filter(|s| s.path == path)?;
                let name = src.name();
                let line = match &r {
                    Ok(m) => (LogKind::Dim, format!("{name}: {}", report::media_line(m))),
                    Err(e) => (LogKind::Bad, format!("{name}: {e}")),
                };
                src.info = Some(r);
                self.log(line.0, line.1);
                self.default_ticks(slot);
                return match slot {
                    None => {
                        // Donor ticks depend on the target's languages.
                        for i in 0..self.donors.len() {
                            if !self.donors[i].audio.iter().any(|x| *x) {
                                self.default_ticks(Some(i));
                            }
                        }
                        Some(Update::TargetProbed)
                    }
                    Some(i) => Some(Update::DonorProbed(i)),
                };
            }
            Msg::Analyzed(i, a) => {
                for l in report::analysis_lines(&a) {
                    let kind = if l.starts_with("warning") { LogKind::Warn } else { LogKind::Normal };
                    self.log(kind, l);
                }
                if let Some(d) = self.donors.get_mut(i) {
                    d.analysis = Some(*a);
                }
                // A re-segmentation of the old analysis no longer applies.
                if let Some(r) = self.reseg.get_mut(i) {
                    r.0 += 1;
                    r.2 = false;
                }
            }
            // From before the donor's analysis was replaced: only the job is over.
            Msg::Resegmented(i, generation, _) | Msg::ResegmentFailed(i, generation, _)
                if self.reseg.get(i).is_none_or(|r| r.0 != generation) =>
            {
                if let Some(r) = self.reseg.get_mut(i) {
                    r.1 = false;
                }
            }
            Msg::Resegmented(i, _, a) => {
                self.reseg[i].1 = false;
                if let Some(d) = self.donors.get_mut(i) {
                    if d.analysis.is_some() {
                        // Segment nudges belong to the old segments.
                        d.segment_nudges_ms.clear();
                        d.analysis = Some(*a);
                    }
                }
                self.stage = "segments updated".into();
                if std::mem::take(&mut self.reseg[i].2) {
                    self.resegment(i);
                } else {
                    self.replan();
                }
                return Some(Update::AnalysisDone);
            }
            Msg::ResegmentFailed(i, _, e) => {
                self.reseg[i].1 = false;
                self.reseg[i].2 = false;
                self.log(LogKind::Bad, format!("updating the segments failed: {e}"));
            }
            Msg::AnalysisDone => {
                self.phase = Phase::Idle;
                self.stage = "analysis done".into();
                self.fraction = 1.0;
                self.focus_donor = self.active_donors().first().copied().unwrap_or(0);
                self.replan();
                if let Some(Err(e)) = &self.plan {
                    let e = format!("plan: {e}");
                    self.log(LogKind::Warn, e);
                }
                self.step = Step::Analysis;
                self.done_job("Analysis");
                return Some(Update::AnalysisDone);
            }
            Msg::Muxed(r) => {
                self.phase = Phase::Idle;
                self.fraction = 1.0;
                for l in report::verification_lines(&r.verification) {
                    let kind = if l.contains("FAIL") {
                        LogKind::Bad
                    } else if l.contains("[ ?? ]") {
                        LogKind::Warn
                    } else {
                        LogKind::Normal
                    };
                    self.log(kind, l);
                }
                match (&r.file, r.verdict) {
                    (Some(f), Verdict::Pass) => self.log(LogKind::Good, format!("PASS  wrote {}", f.display())),
                    (Some(f), Verdict::Unverified) => self.log(
                        LogKind::Warn,
                        format!("UNVERIFIED  wrote {}; the sync could not be measured, check it by ear", f.display()),
                    ),
                    (Some(f), Verdict::Fail) => self.log(LogKind::Bad, format!("FAIL  kept {}", f.display())),
                    (None, _) => self.log(LogKind::Bad, "FAIL  verification failed; output removed".into()),
                }
                self.stage = match r.verdict {
                    Verdict::Pass => "verified".into(),
                    Verdict::Unverified => "written, sync not measurable".into(),
                    Verdict::Fail => "verification failed".into(),
                };
                self.output_info = None;
                if let (Some(f), Ok(tools)) = (r.file.clone(), self.tools.clone()) {
                    let (tx, wake) = (self.tx.clone(), self.wake.clone());
                    std::thread::spawn(move || {
                        let res = probe(&tools, &f).map_err(|e| format!("{e:#}"));
                        let _ = tx.send(Msg::OutputProbed(f, res));
                        wake();
                    });
                }
                self.result = Some(*r);
                self.prune_cache();
                self.done_job("Mux and verification");
                return Some(Update::Muxed);
            }
            Msg::OutputProbed(path, res) => {
                if self.result.as_ref().and_then(|r| r.file.as_ref()) == Some(&path) {
                    self.output_info = Some(res);
                }
            }
            Msg::BatchRow(k, state) => {
                let row = self.folders.rows.get_mut(k)?;
                if let RowState::Done(o) = &state {
                    let kind = match o.status {
                        Status::Pass => LogKind::Good,
                        Status::Unverified => LogKind::Warn,
                        Status::Fail | Status::Error => LogKind::Bad,
                        _ => LogKind::Normal,
                    };
                    let line = format!("{:<9} {}  {}", o.status.word(), row.name(), o.detail);
                    row.state = state;
                    self.log(kind, line);
                } else {
                    row.state = state;
                }
            }
            Msg::BatchDone(cancelled) => {
                self.phase = Phase::Idle;
                self.fraction = 1.0;
                let statuses = self.folders.rows.iter().filter_map(|r| match &r.state {
                    RowState::Done(o) => Some(o.status),
                    _ => None,
                });
                let (pass, unverified, fail) = statuses.fold((0, 0, 0), |(p, u, f), s| match s {
                    Status::Pass => (p + 1, u, f),
                    Status::Unverified => (p, u + 1, f),
                    Status::Fail | Status::Error => (p, u, f + 1),
                    _ => (p, u, f),
                });
                let unverified = if unverified > 0 { format!(", {unverified} unverified") } else { String::new() };
                self.stage = if cancelled {
                    "cancelled".into()
                } else {
                    format!("batch done: {pass} passed{unverified}, {fail} failed")
                };
                let stage = self.stage.clone();
                self.log(if cancelled { LogKind::Warn } else { LogKind::Normal }, stage);
                self.prune_cache();
                self.done_job(if cancelled { "Cancelled" } else { "Batch" });
                return Some(Update::BatchDone);
            }
            Msg::Checks(v) => {
                for c in v.iter().filter(|c| !c.ok) {
                    self.log(if c.required { LogKind::Bad } else { LogKind::Warn }, c.line());
                }
                self.install = v;
            }
            Msg::CachePruned(removed, now) => {
                if removed.files > 0 {
                    let line = format!("cache pruned: {} in {} files", report::size(removed.bytes), removed.files);
                    self.log(LogKind::Dim, line);
                }
                self.cache_size = Some(now.bytes);
            }
            Msg::Failed(e) => {
                self.phase = Phase::Idle;
                let cancelled = e.ends_with("cancelled");
                self.stage = if cancelled { "cancelled".into() } else { "failed".into() };
                self.log(if cancelled { LogKind::Warn } else { LogKind::Bad }, e);
                self.done_job(if cancelled { "Cancelled" } else { "Failed" });
                return Some(Update::Failed { cancelled });
            }
        }
        None
    }

    fn done_job(&mut self, what: &str) {
        if let Some(t) = self.job_start.take() {
            self.last_job = Some((what.to_string(), t.elapsed()));
        }
    }
}

/// Audio level for a timeline lane: the analysis envelope (cached once analyzed) as `points`
/// peaks scaled between the 5th and 99.5th percentile, and the file's duration in the envelope.
pub fn level(tools: &Tools, media: &MediaInfo, track: usize, points: usize) -> Option<(Vec<f32>, f64)> {
    let cache = crate::cache::dir();
    let env = decode::envelope(
        tools,
        &media.path,
        media.audio.get(track)?,
        media.duration,
        cache.as_deref(),
        &crate::progress::Silent,
    )
    .ok()?;
    Some((level_points(&env.data, points), env.duration()))
}

fn level_points(env: &[f32], points: usize) -> Vec<f32> {
    if env.is_empty() {
        return vec![];
    }
    let per = env.len().div_ceil(points.max(1)).max(1);
    let peaks: Vec<f32> = env.chunks(per).map(|c| c.iter().copied().fold(f32::MIN, f32::max)).collect();
    let mut sorted = peaks.clone();
    sorted.sort_by(f32::total_cmp);
    let lo = sorted[(sorted.len() as f32 * 0.05) as usize];
    let hi = sorted[((sorted.len() as f32 * 0.995) as usize).min(sorted.len() - 1)];
    let span = (hi - lo).max(1e-6);
    peaks.iter().map(|x| ((x - lo) / span).clamp(0.0, 1.0)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session() -> Session {
        // No ffmpeg in unit tests: probing is skipped, paths are still assigned.
        Session::new(Err("no tools in tests".into()), Settings::default(), Arc::new(|| {}))
    }

    #[test]
    fn install_notices_hide_only_optional_checks() {
        let mut s = session();
        s.handle(Msg::Checks(vec![
            Check::found("ffprobe", true, "/usr/bin/ffprobe"),
            Check::missing("ffmpeg", true, "not found", Some(crate::tools::FFMPEG_URL)),
            Check::missing("mkvmerge", false, "not found", Some(crate::tools::MKVTOOLNIX_URL)),
        ]));
        let names = |s: &Session| s.notices().map(|c| c.name.clone()).collect::<Vec<_>>();
        assert_eq!(names(&s), ["ffmpeg", "mkvmerge"]);
        assert!(s.log.iter().any(|(k, l)| *k == LogKind::Warn && l.contains(crate::tools::MKVTOOLNIX_URL)));
        s.hide_check("mkvmerge");
        s.hide_check("ffmpeg");
        assert_eq!(names(&s), ["ffmpeg"]);
        assert_eq!(s.settings.hidden_checks, ["mkvmerge", "ffmpeg"]);
    }

    #[test]
    fn files_become_target_then_donors() {
        let mut s = session();
        s.add_files(vec!["/m/target.mkv".into(), "/m/de.mp4".into(), "/m/fr.mp4".into()]);
        assert_eq!(s.target.as_ref().unwrap().path, PathBuf::from("/m/target.mkv"));
        assert_eq!(s.donors.len(), 2);
        assert_eq!(s.donors[1].src.path, PathBuf::from("/m/fr.mp4"));
    }

    #[test]
    fn nothing_starts_without_probed_files() {
        let mut s = session();
        s.add_files(vec!["/m/target.mkv".into(), "/m/de.mp4".into()]);
        s.start_analysis();
        s.start_mux(false);
        assert_eq!(s.phase, Phase::Idle);
        assert!(!s.can_analyze() && !s.can_mux());
    }

    #[test]
    fn a_donor_without_ticks_takes_no_part() {
        let mut s = session();
        s.add_files(vec!["/m/target.mkv".into(), "/m/de.mp4".into()]);
        s.donors[0].audio = vec![false];
        assert!(!s.donors[0].ticked());
        s.donors[0].subs = vec![true];
        assert!(s.donors[0].ticked());
    }

    #[test]
    fn removing_a_donor_returns_to_the_sources_step() {
        let mut s = session();
        s.add_files(vec!["/m/target.mkv".into(), "/m/de.mp4".into(), "/m/fr.mp4".into()]);
        s.step = Step::Output;
        s.remove_donor(0);
        assert_eq!(s.donors.len(), 1);
        assert_eq!(s.step, Step::Sources);
    }

    #[test]
    fn nudges_go_to_the_dub_or_one_segment() {
        let mut d = Donor::new("/m/de.mp4".into());
        d.nudge(None, 10.0);
        d.nudge(Some(2), -20.0);
        assert_eq!(d.nudge_of(None), 10.0);
        assert_eq!(d.segment_nudges_ms, vec![0.0, 0.0, -20.0]);
        d.reset_nudge(Some(2));
        assert_eq!(d.nudge_of(Some(2)), 0.0);
    }

    #[test]
    fn folders_pair_into_a_queue_with_the_unpaired_last() {
        let root = std::env::temp_dir().join(format!("driftless-folders-{}", std::process::id()));
        let (t, d) = (root.join("t"), root.join("d"));
        std::fs::create_dir_all(&t).unwrap();
        std::fs::create_dir_all(&d).unwrap();
        for f in [t.join("Show.S01E01.mkv"), t.join("Show.S01E02.mkv"), d.join("show s01e02 GER.mp4")] {
            std::fs::write(f, b"").unwrap();
        }
        let mut s = session();
        s.set_batch_targets(t.clone());
        assert!(!s.can_run_batch(), "no donor folder yet");
        s.add_batch_donors(d.clone());
        let rows = &s.folders.rows;
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].name(), "Show.S01E02.mkv");
        assert_eq!(rows[0].donors[0].as_ref().unwrap().0, d.join("show s01e02 GER.mp4"));
        assert!(rows[0].paired() && !rows[1].paired());
        assert!(rows[1].reason().unwrap().contains("S01E01"));
        assert_eq!(s.folders.counts(), (1, 0));
        // The unpaired one paired by hand, then the first left out.
        s.set_row_donor(1, 0, Some(d.join("show s01e02 GER.mp4")));
        assert!(s.folders.rows[1].paired());
        assert_eq!(s.folders.rows[1].weakest(), Some(Match::Manual));
        s.set_row_donor(0, 0, None);
        assert_eq!(s.folders.counts(), (1, 0));
        s.remove_batch_donors(0);
        assert!(s.folders.rows.iter().all(|r| r.donors.is_empty() && !r.paired()));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn batch_dub_names_follow_their_donor_folder() {
        let mut s = session();
        s.folders.donors = vec!["/d1".into(), "/d2".into()];
        s.folders.names_mut(1).language = Some("ger".into());
        s.folders.names_mut(1).title = Some("  ".into());
        let o = s.batch_options();
        assert!(o.plan.donors[0].names.is_empty());
        let (kind, track, n) = &o.plan.donors[1].names[0];
        assert_eq!((*kind, *track), (Kind::Audio, crate::plan::ALL_TRACKS));
        assert_eq!((n.language.as_deref(), n.title.as_deref()), (Some("ger"), None));
        // Removing D1 moves D2's names up with it.
        s.remove_batch_donors(0);
        assert_eq!(s.folders.names(0).language.as_deref(), Some("ger"));
    }
}
