//! GUI state, the three steps (sources → analysis → output), and the worker threads. Analysis and
//! mux run through the same core calls as the CLI and TUI (`analyze`, `Plan::build`,
//! `pipeline::mux_and_verify`); this file only routes events and keeps the user's choices.

use crate::lanes::Lanes;
use crate::player::{self, Listen, Player};
use driftless_core::analyze::{self, Analysis, AnalyzeOptions, GapKind, Probe};
use driftless_core::pipeline::{self, MuxOptions, MuxResult};
use driftless_core::plan::{DefaultAudio, DonorOptions, Kind, Muxer, Source as Src, TrackId, TrackNames};
use driftless_core::probe::MediaInfo;
use driftless_core::{Codec, Event, Plan, PlanOptions, Progress, Tools, probe, report};
use eframe::egui;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};

pub const CODECS: [&str; 7] = ["auto", "copy", "flac", "aac", "ac3", "eac3", "opus"];
pub const MUXERS: [&str; 3] = ["auto", "ffmpeg", "mkvmerge"];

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
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum LogKind {
    Normal,
    Dim,
    Good,
    Warn,
    Bad,
}

/// Options remembered between runs (eframe storage).
#[derive(Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub last_dir: Option<PathBuf>,
    pub codec: usize,
    pub muxer: usize,
    pub threshold_ms: f64,
    pub fill: bool,
    /// ffmpeg -max_interleave_delta 0 on every mux.
    pub strict_interleave: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { last_dir: None, codec: 0, muxer: 0, threshold_ms: 40.0, fill: true, strict_interleave: false }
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
    pub linear: bool,
    pub analysis: Option<Analysis>,
    /// Language (ISO 639-2/B) and title chosen for an added track (`kind`, order); empty = default.
    pub names: Vec<(Kind, usize, TrackNames)>,
}

impl Donor {
    pub fn ticked(&self) -> bool {
        self.audio.iter().chain(&self.subs).any(|x| *x)
    }
}

/// The default audio track of the output, in app terms.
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

enum Msg {
    Event(Option<usize>, Event),
    Probed(Option<usize>, PathBuf, Result<MediaInfo, String>),
    Analyzed(usize, Box<Analysis>),
    AnalysisDone,
    Muxed(Box<MuxResult>),
    OutputProbed(PathBuf, Result<MediaInfo, String>),
    Failed(String),
}

/// Forwards core events to the UI thread (tagged with the donor) and wakes it up.
struct ChanProgress {
    tx: Sender<Msg>,
    ctx: egui::Context,
    cancel: Arc<AtomicBool>,
    donor: Option<usize>,
}

impl ChanProgress {
    fn send(&self, m: Msg) {
        let _ = self.tx.send(m);
        self.ctx.request_repaint();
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

pub struct App {
    pub ctx: egui::Context,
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
    /// App donor index of each `plan.donors[i]`.
    pub plan_donors: Vec<usize>,
    pub result: Option<MuxResult>,
    /// Output path typed or chosen; empty = the plan's default.
    pub output: String,
    pub default_audio: DefaultPick,
    pub log: Vec<(LogKind, String)>,
    pub show_log: bool,
    pub show_checks: bool,
    /// The written file's probe (before/after view).
    pub output_info: Option<Result<MediaInfo, String>>,
    /// When the running (or last) job started, and how long the last one took.
    pub job_start: Option<std::time::Instant>,
    pub last_job: Option<(String, std::time::Duration)>,
    pub more_options: bool,
    /// Language/title for kept target tracks.
    pub target_names: Vec<(Kind, usize, TrackNames)>,
    pub drop_chapters: bool,
    pub drop_attachments: bool,
    /// The player's nudge applies to the segment at the playhead (else to the whole dub).
    pub nudge_segment: bool,
    /// Target audio track the analysis uses as reference (`None`: automatic).
    pub target_ref: Option<usize>,
    /// Drift viewer's vertical range in ms (`None`: fit to the measurements).
    pub drift_y: Option<(f64, f64)>,
    /// Extra height (px) given to the track lanes above the drift viewer (separator drag).
    pub tracks_extra: f32,
    /// Compare sides chosen by the user (0 = target, `i + 1` = donor `i`); `None`: automatic.
    pub compare_pick: Option<[usize; 2]>,
    pub player: Option<Player>,
    pub lanes: Lanes,
    /// Visible timeline range (seconds).
    pub view: (f64, f64),
    /// Donor whose offsets the measurement lane shows.
    pub focus_donor: usize,
    pub confirm_overwrite: bool,
    pub smoke: crate::smoke::Smoke,
    cancel: Arc<AtomicBool>,
    close_when_idle: bool,
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
}

const STORAGE_KEY: &str = "driftless-settings";

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>, files: Vec<PathBuf>) -> Self {
        crate::theme::apply(&cc.egui_ctx);
        let settings: Settings = cc.storage.and_then(|s| eframe::get_value(s, STORAGE_KEY)).unwrap_or_default();
        Self::with(cc.egui_ctx.clone(), settings, files)
    }

    pub fn with(ctx: egui::Context, settings: Settings, files: Vec<PathBuf>) -> Self {
        let (tx, rx) = channel();
        let tools = Tools::locate().map_err(|e| format!("{e:#}"));
        let player = tools.as_ref().ok().map(|t| Player::new(t.clone()));
        let mut app = App {
            ctx,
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
            result: None,
            output: String::new(),
            default_audio: DefaultPick::Keep,
            log: vec![],
            show_log: false,
            show_checks: false,
            output_info: None,
            job_start: None,
            last_job: None,
            more_options: false,
            target_names: vec![],
            drop_chapters: false,
            drop_attachments: false,
            nudge_segment: false,
            target_ref: None,
            drift_y: None,
            tracks_extra: 0.0,
            compare_pick: None,
            player,
            lanes: Lanes::empty(),
            view: (0.0, 0.0),
            focus_donor: 0,
            confirm_overwrite: false,
            smoke: crate::smoke::Smoke::from_env(),
            cancel: Arc::new(AtomicBool::new(false)),
            close_when_idle: false,
            tx,
            rx,
        };
        match &app.tools {
            Ok(t) => {
                let mkv = t.mkvmerge.as_ref().map(|p| format!(", mkvmerge {}", p.display())).unwrap_or_default();
                app.log(LogKind::Dim, format!("ffmpeg: {}{mkv}", t.ffmpeg.display()))
            }
            Err(e) => {
                let e = format!("{e}. Put ffmpeg.exe and ffprobe.exe next to driftless-gui.exe or on PATH.");
                app.log(LogKind::Bad, e)
            }
        }
        app.add_files(files);
        app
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
        self.target_ref = None;
        self.drift_y = None;
        self.lanes = Lanes::empty();
        self.invalidate_all();
        self.probe(None, p);
    }

    pub fn add_donor(&mut self, p: PathBuf) {
        self.remember_dir(&p);
        self.donors.push(Donor {
            src: Source::new(p.clone()),
            audio: vec![],
            subs: vec![],
            nudge_ms: 0.0,
            segment_nudges_ms: vec![],
            ref_track: None,
            linear: false,
            analysis: None,
            names: vec![],
        });
        let i = self.donors.len() - 1;
        self.invalidate_plan();
        self.step = Step::Sources;
        self.probe(Some(i), p);
    }

    pub fn remove_target(&mut self) {
        self.target = None;
        self.target_audio.clear();
        self.target_subs.clear();
        self.lanes = Lanes::empty();
        self.invalidate_all();
        if let Some(p) = &mut self.player {
            p.set_spec(None);
        }
    }

    pub fn remove_donor(&mut self, i: usize) {
        if i < self.donors.len() {
            self.donors.remove(i);
            self.focus_donor = 0;
            self.invalidate_plan();
            self.step = Step::Sources;
            self.sync_player();
        }
    }

    fn remember_dir(&mut self, p: &Path) {
        if let Some(dir) = p.parent().filter(|d| d.is_dir()) {
            self.settings.last_dir = Some(dir.to_path_buf());
        }
    }

    fn probe(&mut self, donor: Option<usize>, path: PathBuf) {
        let Ok(tools) = self.tools.clone() else { return };
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        std::thread::spawn(move || {
            let r = probe(&tools, &path).map_err(|e| format!("{e:#}"));
            let _ = tx.send(Msg::Probed(donor, path, r));
            ctx.request_repaint();
        });
    }

    /// A new target: every analysis is void.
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
        self.plan_donors.clear();
        self.result = None;
        self.verify_live.clear();
    }

    /// Default ticks for a freshly probed file.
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
            self.sync_player();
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
                self.sync_player();
            }
        }
    }

    /// Picture sources for the compare mode: 0 = the target, `i + 1` = donor `i` (donors in the plan
    /// with video).
    pub fn compare_sources(&self) -> Vec<(usize, String)> {
        let mut v = vec![(0, "Target".to_string())];
        for &i in &self.plan_donors {
            if self.donors[i].src.ok().is_some_and(|m| m.video.is_some()) {
                v.push((i + 1, format!("D{}", i + 1)));
            }
        }
        v
    }

    /// The two compare sides in effect: the user's pick, else the target against the donor heard.
    pub fn compare_pair(&self) -> [usize; 2] {
        let sources = self.compare_sources();
        let ok = |k: usize| sources.iter().any(|s| s.0 == k);
        match self.compare_pick {
            Some([a, b]) if ok(a) && ok(b) => [a, b],
            _ => {
                let heard = self.nudge_focus().map(|(i, _)| i + 1).filter(|&k| ok(k));
                [0, heard.or(sources.get(1).map(|s| s.0)).unwrap_or(0)]
            }
        }
    }

    /// Keep the player's compare sides on the chosen sources.
    fn sync_compare(&mut self) {
        let side = |k: usize| -> Option<(MediaInfo, driftless_core::plan::DonorPlan)> {
            let i = k.checked_sub(1)?;
            let j = self.plan_donors.iter().position(|&x| x == i)?;
            let dp = self.plan_ok()?.donors.get(j)?.clone();
            Some((self.donors[i].src.ok()?.clone(), dp))
        };
        let [a, b] = self.compare_pair();
        let sides = [side(a), side(b)];
        if let Some(p) = &mut self.player {
            p.set_compare(sides);
        }
    }

    /// The donor the player's nudge works on (the dub being heard, else the first dub) and, when the
    /// nudge applies to one segment, that segment's index (the one under the playhead).
    pub fn nudge_focus(&self) -> Option<(usize, Option<usize>)> {
        let pl = self.player.as_ref()?;
        let spec = pl.spec()?;
        let n_orig = spec.originals.len();
        let track = if pl.listen.track >= n_orig { pl.listen.track } else { n_orig };
        let label = &spec.dub(track)?.label;
        let i = label.rsplit("· D").next()?.parse::<usize>().ok()?.checked_sub(1)?;
        let d = self.donors.get(i)?;
        let seg = d
            .analysis
            .as_ref()
            .filter(|a| a.segments.len() > 1 && !d.linear && self.nudge_segment)
            .map(|a| a.segments.iter().rposition(|s| s.start <= pl.position).unwrap_or(0));
        Some((i, seg))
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
                    ..AnalyzeOptions::default()
                };
                (i, d.src.ok().unwrap().clone(), opts)
            })
            .collect();
        self.invalidate_plan();
        self.live.clear();
        self.phase = Phase::Analyzing;
        let base = self.progress(None);
        let n = jobs.len();
        std::thread::spawn(move || {
            for (k, (i, d, opts)) in jobs.into_iter().enumerate() {
                let p = ChanProgress { donor: Some(i), ..base.clone_for() };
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

    /// Spots to look at, from every analysis.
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
        let donors = used
            .iter()
            .map(|&i| {
                let d = &self.donors[i];
                DonorOptions {
                    audio: Some(pick(&d.audio)),
                    subs: pick(&d.subs),
                    names: d
                        .names
                        .iter()
                        .map(|n| {
                            let clean = |s: &Option<String>| {
                                s.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(String::from)
                            };
                            (n.0, n.1, TrackNames { language: clean(&n.2.language), title: clean(&n.2.title) })
                        })
                        .collect(),
                    nudge: d.nudge_ms / 1000.0,
                    segment_nudges: d.segment_nudges_ms.iter().map(|x| x / 1000.0).collect(),
                    linear: d.linear,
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
            muxer: Muxer::parse(MUXERS[self.settings.muxer.min(2)]),
            mkvmerge_available: mkvmerge,
            target_names: self
                .target_names
                .iter()
                .map(|n| {
                    let clean =
                        |s: &Option<String>| s.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(String::from);
                    (n.0, n.1, TrackNames { language: clean(&n.2.language), title: clean(&n.2.title) })
                })
                .collect(),
            tweaks: driftless_core::plan::MuxTweaks {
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
            self.plan_donors.clear();
            self.sync_player();
            return;
        }
        let (o, used) = self.plan_options();
        let pairs: Vec<(&Analysis, &MediaInfo)> = used
            .iter()
            .map(|&i| (self.donors[i].analysis.as_ref().unwrap(), self.donors[i].src.ok().unwrap()))
            .collect();
        self.plan = Some(Plan::build(&t, &pairs, &o).map_err(|e| format!("{e:#}")));
        self.plan_donors = used;
        self.sync_player();
    }

    pub fn plan_ok(&self) -> Option<&Plan> {
        self.plan.as_ref().and_then(|p| p.as_ref().ok())
    }

    /// Point the player at the target and the planned dubs.
    pub fn sync_player(&mut self) {
        let Some(t) = self.target_info().cloned() else { return };
        let mut dubs = Vec::new();
        let mut ref_track = analyze::pick_target_track(&t, None).unwrap_or(0);
        let kept: Vec<usize> = match self.plan_ok() {
            Some(p) => p.target_audio.clone(),
            None => (0..t.audio.len()).filter(|&k| self.target_audio.get(k).copied().unwrap_or(true)).collect(),
        };
        if let Some(plan) = self.plan_ok() {
            if let Some(first) = plan.donors.first() {
                ref_track = first.target_ref_track;
            }
            for (k, dp) in plan.donors.iter().enumerate() {
                let i = self.plan_donors[k];
                let Some(info) = self.donors[i].src.ok() else { continue };
                for a in &dp.audio {
                    let name = a
                        .language
                        .as_deref()
                        .and_then(driftless_core::lang::normalize)
                        .map(|l| l.name)
                        .unwrap_or("Undetermined");
                    dubs.push(player::Dub {
                        label: format!("{name} · D{}", i + 1),
                        donor: info.clone(),
                        track: a.track,
                        plan: dp.clone(),
                    });
                }
            }
        }
        let originals: Vec<player::Original> = kept
            .iter()
            .map(|&k| {
                let name = t.audio[k]
                    .language
                    .as_deref()
                    .and_then(driftless_core::lang::normalize)
                    .map(|l| l.name)
                    .unwrap_or("Undetermined");
                player::Original { label: name.to_string(), track: k }
            })
            .collect();
        if let Some(p) = &mut self.player {
            let had_dubs = p.spec().is_some_and(|s| !s.dubs.is_empty());
            let n_orig = originals.len();
            p.set_spec(Some(player::Spec { target: t, ref_track, originals, dubs: dubs.clone() }));
            if !had_dubs && !dubs.is_empty() {
                p.set_listen(Listen { track: n_orig, alternate: false });
            }
        }
    }

    // ---- mux -------------------------------------------------------------------------------

    pub fn can_mux(&self) -> bool {
        !self.busy() && self.plan_ok().is_some()
    }

    /// Mux button: confirm first if the output exists.
    pub fn ask_mux(&mut self) {
        if let Some(p) = self.plan_ok() {
            if p.output.exists() {
                self.confirm_overwrite = true;
            } else {
                self.start_mux(false);
            }
        }
    }

    pub fn start_mux(&mut self, force: bool) {
        self.confirm_overwrite = false;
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
        let opts = MuxOptions { threshold_ms: self.settings.threshold_ms, force, ..MuxOptions::default() };
        if let Some(p) = &mut self.player {
            p.pause();
        }
        self.phase = Phase::Muxing;
        self.verify_live.clear();
        self.result = None;
        let p = self.progress(None);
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

    // ---- jobs ------------------------------------------------------------------------------

    fn progress(&mut self, donor: Option<usize>) -> ChanProgress {
        self.cancel = Arc::new(AtomicBool::new(false));
        self.stage.clear();
        self.fraction = 0.0;
        self.job_start = Some(std::time::Instant::now());
        ChanProgress { tx: self.tx.clone(), ctx: self.ctx.clone(), cancel: self.cancel.clone(), donor }
    }

    pub fn cancel(&mut self) {
        if self.busy() && !self.cancel.swap(true, Ordering::Relaxed) {
            self.log(LogKind::Warn, "cancelling...".into());
        }
    }

    /// Window close while a job runs: cancel it (the pipeline removes partial files) and close after.
    /// Returns true if the close should go ahead now.
    pub fn close_requested(&mut self) -> bool {
        if !self.busy() {
            return true;
        }
        self.close_when_idle = true;
        self.cancel();
        false
    }

    /// Drain worker messages. Returns true when a deferred close is due.
    pub fn pump(&mut self) -> bool {
        while let Ok(m) = self.rx.try_recv() {
            self.handle(m);
        }
        self.close_when_idle && !self.busy()
    }

    fn handle(&mut self, m: Msg) {
        match m {
            Msg::Event(_, Event::Stage(s)) => {
                self.log(LogKind::Normal, format!("• {s}"));
                self.stage = s;
                self.fraction = 0.0;
            }
            Msg::Event(_, Event::Fraction(f)) => self.fraction = f,
            Msg::Event(_, Event::Info(s)) => self.log(LogKind::Dim, format!("  {s}")),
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
                let Some(src) = src.filter(|s| s.path == path) else { return };
                let name = src.name();
                match &r {
                    Ok(m) => self.log(LogKind::Dim, format!("{name}: {}", report::media_line(m))),
                    Err(e) => self.log(LogKind::Bad, format!("{name}: {e}")),
                }
                let src = match slot {
                    None => self.target.as_mut(),
                    Some(i) => self.donors.get_mut(i).map(|d| &mut d.src),
                };
                if let Some(src) = src {
                    src.info = Some(r);
                }
                self.default_ticks(slot);
                if slot.is_none() {
                    // Donor ticks depend on the target's languages.
                    for i in 0..self.donors.len() {
                        if !self.donors[i].audio.iter().any(|x| *x) {
                            self.default_ticks(Some(i));
                        }
                    }
                    if let (Ok(tools), Some(t)) = (self.tools.clone(), self.target_info().cloned()) {
                        self.lanes = Lanes::for_target(&tools, &t);
                        self.view = (0.0, t.duration);
                    }
                    self.sync_player();
                }
            }
            Msg::Analyzed(i, a) => {
                for l in report::analysis_lines(&a) {
                    let kind = if l.starts_with("warning") { LogKind::Warn } else { LogKind::Normal };
                    self.log(kind, l);
                }
                if let Some(d) = self.donors.get_mut(i) {
                    d.analysis = Some(*a);
                }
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
                if let (Ok(tools), Some(t)) = (self.tools.clone(), self.target_info().cloned()) {
                    let track = self.plan_ok().and_then(|p| p.donors.first()).map(|d| d.target_ref_track).unwrap_or(0);
                    self.lanes.load_level(&tools, &t, track);
                    let jobs: Vec<(usize, MediaInfo, usize)> = self
                        .active_donors()
                        .into_iter()
                        .filter_map(|i| {
                            let d = &self.donors[i];
                            Some((i, d.src.ok()?.clone(), d.analysis.as_ref()?.dub.track))
                        })
                        .collect();
                    self.lanes.load_donor_levels(&tools, jobs);
                }
                self.step = Step::Analysis;
                self.done_job("Analysis");
            }
            Msg::Muxed(r) => {
                self.phase = Phase::Idle;
                self.fraction = 1.0;
                for l in report::verification_lines(&r.verification) {
                    let kind = if l.contains("FAIL") { LogKind::Bad } else { LogKind::Normal };
                    self.log(kind, l);
                }
                match (&r.file, r.pass) {
                    (Some(f), true) => self.log(LogKind::Good, format!("PASS  wrote {}", f.display())),
                    (Some(f), false) => self.log(LogKind::Bad, format!("FAIL  kept {}", f.display())),
                    (None, _) => self.log(LogKind::Bad, "FAIL  verification failed; output removed".into()),
                }
                self.stage = if r.pass { "verified".into() } else { "verification failed".into() };
                self.output_info = None;
                if let (Some(f), Ok(tools)) = (r.file.clone(), self.tools.clone()) {
                    let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
                    std::thread::spawn(move || {
                        let res = probe(&tools, &f).map_err(|e| format!("{e:#}"));
                        let _ = tx.send(Msg::OutputProbed(f, res));
                        ctx.request_repaint();
                    });
                }
                self.result = Some(*r);
                self.done_job("Mux and verification");
            }
            Msg::OutputProbed(path, res) => {
                if self.result.as_ref().and_then(|r| r.file.as_ref()) == Some(&path) {
                    self.output_info = Some(res);
                }
            }
            Msg::Failed(e) => {
                self.phase = Phase::Idle;
                let cancelled = e.ends_with("cancelled");
                self.stage = if cancelled { "cancelled".into() } else { "failed".into() };
                self.log(if cancelled { LogKind::Warn } else { LogKind::Bad }, e);
                if !cancelled {
                    self.show_log = true;
                }
                self.done_job(if cancelled { "Cancelled" } else { "Failed" });
            }
        }
    }

    fn done_job(&mut self, what: &str) {
        if let Some(t) = self.job_start.take() {
            self.last_job = Some((what.to_string(), t.elapsed()));
        }
    }
}

impl ChanProgress {
    fn clone_for(&self) -> ChanProgress {
        ChanProgress { tx: self.tx.clone(), ctx: self.ctx.clone(), cancel: self.cancel.clone(), donor: self.donor }
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if self.pump() {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        if ctx.input(|i| i.viewport().close_requested()) && !self.close_requested() {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
        }
        let dropped: Vec<PathBuf> = ctx.input(|i| i.raw.dropped_files.iter().filter_map(|f| f.path.clone()).collect());
        if !dropped.is_empty() && !self.busy() {
            self.add_files(dropped);
        }
        self.lanes.poll(ctx);
        self.sync_compare();
        if let Some(p) = &mut self.player {
            p.update(ctx);
        }
        if ctx.input(|i| i.key_pressed(egui::Key::F11)) {
            let full = ctx.input(|i| i.viewport().fullscreen.unwrap_or(false));
            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(!full));
        }
        crate::ui::draw(ctx, self);
        crate::smoke::Smoke::step(self, ctx);
        if self.busy() {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
    }

    /// Opaque, in the window's own background colour: nothing behind the window shows through
    /// while it is resized or switched to fullscreen.
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        egui::Rgba::from(crate::theme::BG).to_array()
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        eframe::set_value(storage, STORAGE_KEY, &self.settings);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app() -> App {
        let mut a = App::with(egui::Context::default(), Settings::default(), vec![]);
        // No ffmpeg in unit tests: probing is skipped, paths are still assigned.
        a.tools = Err("no tools in tests".into());
        a.player = None;
        a
    }

    #[test]
    fn dropped_files_become_target_then_donors() {
        let mut a = app();
        a.add_files(vec!["/m/target.mkv".into(), "/m/de.mp4".into(), "/m/fr.mp4".into()]);
        assert_eq!(a.target.as_ref().unwrap().path, PathBuf::from("/m/target.mkv"));
        assert_eq!(a.donors.len(), 2);
        assert_eq!(a.donors[1].src.path, PathBuf::from("/m/fr.mp4"));
    }

    #[test]
    fn nothing_starts_without_probed_files() {
        let mut a = app();
        a.add_files(vec!["/m/target.mkv".into(), "/m/de.mp4".into()]);
        a.start_analysis();
        a.ask_mux();
        assert_eq!(a.phase, Phase::Idle);
        assert!(!a.can_analyze() && !a.can_mux());
    }

    #[test]
    fn a_donor_without_ticks_takes_no_part() {
        let mut a = app();
        a.add_files(vec!["/m/target.mkv".into(), "/m/de.mp4".into()]);
        a.donors[0].audio = vec![false];
        assert!(!a.donors[0].ticked());
        a.donors[0].subs = vec![true];
        assert!(a.donors[0].ticked());
    }

    #[test]
    fn removing_a_donor_returns_to_the_sources_step() {
        let mut a = app();
        a.add_files(vec!["/m/target.mkv".into(), "/m/de.mp4".into(), "/m/fr.mp4".into()]);
        a.step = Step::Output;
        a.remove_donor(0);
        assert_eq!(a.donors.len(), 1);
        assert_eq!(a.step, Step::Sources);
    }
}
