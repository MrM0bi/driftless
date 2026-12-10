//! GUI state and the worker threads. Analysis and mux run through the same core calls as the CLI
//! and TUI (`analyze`, `Plan::build`, `pipeline::mux_and_verify`); this file only routes events.

use driftless_core::analyze::{self, Analysis, AnalyzeOptions, Probe};
use driftless_core::pipeline::{self, MuxOptions, MuxResult};
use driftless_core::plan::{ALL_TRACKS, DefaultAudio, DonorOptions, Kind, TrackNames};
use driftless_core::probe::MediaInfo;
use driftless_core::{Codec, Event, Plan, PlanOptions, Progress, Tools, probe, report};
use eframe::egui;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};

pub const CODECS: [&str; 7] = ["auto", "copy", "flac", "aac", "ac3", "eac3", "opus"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slot {
    Target,
    Donor,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Idle,
    Analyzing,
    Muxing,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChartMode {
    Residual,
    Offset,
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
    pub threshold_ms: f64,
    pub fill: bool,
    pub default: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { last_dir: None, codec: 0, threshold_ms: 40.0, fill: true, default: false }
    }
}

enum Msg {
    Event(Event),
    Probed(Slot, PathBuf, Result<MediaInfo, String>),
    Analyzed(Box<Analysis>),
    Muxed(Box<MuxResult>),
    Failed(String),
}

/// Forwards core events to the UI thread and wakes it up.
struct ChanProgress {
    tx: Sender<Msg>,
    ctx: egui::Context,
    cancel: Arc<AtomicBool>,
}

impl ChanProgress {
    fn send(&self, m: Msg) {
        let _ = self.tx.send(m);
        self.ctx.request_repaint();
    }
}

impl Progress for ChanProgress {
    fn event(&self, e: Event) {
        self.send(Msg::Event(e));
    }
    fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }
}

pub struct App {
    pub ctx: egui::Context,
    pub tools: Result<Tools, String>,
    pub settings: Settings,
    pub target: String,
    pub donor: String,
    pub output: String,
    pub lang: String,
    /// Donor audio track (order); None = automatic.
    pub dub_track: Option<usize>,
    pub nudge_ms: f64,
    pub linear: bool,
    pub target_info: Option<Result<MediaInfo, String>>,
    pub donor_info: Option<Result<MediaInfo, String>>,
    pub phase: Phase,
    pub stage: String,
    pub fraction: f64,
    pub live: Vec<Probe>,
    pub verify_live: Vec<Probe>,
    pub analysis: Option<Analysis>,
    pub plan: Option<Result<Plan, String>>,
    pub result: Option<MuxResult>,
    pub log: Vec<(LogKind, String)>,
    pub chart: ChartMode,
    /// Overwrite confirmation is open.
    pub confirm_overwrite: bool,
    /// Screen rectangles of the two file rows (drop targets), from the last frame.
    pub drop_rects: [Option<egui::Rect>; 2],
    pub smoke: crate::smoke::Smoke,
    cancel: Arc<AtomicBool>,
    close_when_idle: bool,
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
}

const STORAGE_KEY: &str = "driftless-settings";

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>, target: Option<PathBuf>, donor: Option<PathBuf>) -> Self {
        let settings: Settings = cc.storage.and_then(|s| eframe::get_value(s, STORAGE_KEY)).unwrap_or_default();
        Self::with(cc.egui_ctx.clone(), settings, target, donor)
    }

    pub fn with(ctx: egui::Context, settings: Settings, target: Option<PathBuf>, donor: Option<PathBuf>) -> Self {
        let (tx, rx) = channel();
        let mut app = App {
            ctx,
            tools: Tools::locate().map_err(|e| format!("{e:#}")),
            settings,
            target: String::new(),
            donor: String::new(),
            output: String::new(),
            lang: String::new(),
            dub_track: None,
            nudge_ms: 0.0,
            linear: false,
            target_info: None,
            donor_info: None,
            phase: Phase::Idle,
            stage: String::new(),
            fraction: 0.0,
            live: vec![],
            verify_live: vec![],
            analysis: None,
            plan: None,
            result: None,
            log: vec![],
            chart: ChartMode::Residual,
            confirm_overwrite: false,
            drop_rects: [None, None],
            smoke: crate::smoke::Smoke::from_env(),
            cancel: Arc::new(AtomicBool::new(false)),
            close_when_idle: false,
            tx,
            rx,
        };
        match &app.tools {
            Ok(t) => app.log(LogKind::Dim, format!("ffmpeg: {}", t.ffmpeg.display())),
            Err(e) => {
                let e = format!("{e}. Put ffmpeg.exe and ffprobe.exe next to driftless-gui.exe or on PATH.");
                app.log(LogKind::Bad, e)
            }
        }
        if let Some(t) = target {
            app.set_path(Slot::Target, t);
        }
        if let Some(d) = donor {
            app.set_path(Slot::Donor, d);
        }
        if app.target.is_empty() {
            app.log(LogKind::Dim, "Choose or drop the target (video to keep) and the donor (has the dub).".into());
        }
        app
    }

    pub fn log(&mut self, kind: LogKind, s: String) {
        self.log.push((kind, s));
        if self.log.len() > 1000 {
            self.log.drain(..200);
        }
    }

    pub fn busy(&self) -> bool {
        self.phase != Phase::Idle
    }

    pub fn info(&self, slot: Slot) -> Option<&MediaInfo> {
        match slot {
            Slot::Target => self.target_info.as_ref(),
            Slot::Donor => self.donor_info.as_ref(),
        }
        .and_then(|r| r.as_ref().ok())
    }

    pub fn codec_name(&self) -> &'static str {
        CODECS[self.settings.codec.min(CODECS.len() - 1)]
    }

    /// Set a file slot and probe it.
    pub fn set_path(&mut self, slot: Slot, p: PathBuf) {
        if let Some(dir) = p.parent().filter(|d| d.is_dir()) {
            self.settings.last_dir = Some(dir.to_path_buf());
        }
        let s = p.display().to_string();
        match slot {
            Slot::Target => self.target = s,
            Slot::Donor => self.donor = s,
        }
        self.probe(slot);
    }

    /// Probe the path currently in a slot (after typing, browsing or dropping).
    pub fn probe(&mut self, slot: Slot) {
        let path = PathBuf::from(match slot {
            Slot::Target => self.target.trim(),
            Slot::Donor => self.donor.trim(),
        });
        match slot {
            Slot::Target => self.target_info = None,
            Slot::Donor => {
                self.donor_info = None;
                self.dub_track = None;
            }
        }
        self.invalidate();
        if path.as_os_str().is_empty() {
            return;
        }
        let Ok(tools) = self.tools.clone() else { return };
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        std::thread::spawn(move || {
            let r = probe(&tools, &path).map_err(|e| format!("{e:#}"));
            let _ = tx.send(Msg::Probed(slot, path, r));
            ctx.request_repaint();
        });
    }

    /// Inputs changed: the analysis no longer applies.
    pub fn invalidate(&mut self) {
        self.analysis = None;
        self.plan = None;
        self.result = None;
        self.live.clear();
        self.verify_live.clear();
    }

    /// Files dropped onto the window: onto a file row if the pointer is over one, otherwise into the
    /// first empty slot (target first).
    pub fn dropped(&mut self, files: Vec<PathBuf>, pos: Option<egui::Pos2>) {
        if self.busy() {
            return;
        }
        let hit = pos.and_then(|p| {
            if self.drop_rects[0].is_some_and(|r| r.contains(p)) {
                Some(Slot::Target)
            } else if self.drop_rects[1].is_some_and(|r| r.contains(p)) {
                Some(Slot::Donor)
            } else {
                None
            }
        });
        if let (Some(slot), Some(f)) = (hit, files.first()) {
            self.set_path(slot, f.clone());
            return;
        }
        for f in files {
            let slot = if self.target.trim().is_empty() { Slot::Target } else { Slot::Donor };
            self.set_path(slot, f);
        }
    }

    fn plan_options(&self) -> PlanOptions {
        let language = Some(self.lang.trim()).filter(|s| !s.is_empty()).map(String::from);
        PlanOptions {
            output: Some(self.output.trim()).filter(|s| !s.is_empty()).map(PathBuf::from),
            donors: vec![DonorOptions {
                audio: self.dub_track.map(|t| vec![t]),
                subs: vec![],
                names: vec![(Kind::Audio, ALL_TRACKS, TrackNames { language, title: None })],
                nudge: self.nudge_ms / 1000.0,
                linear: self.linear,
            }],
            codec: Codec::parse(self.codec_name()),
            default_audio: if self.settings.default { DefaultAudio::FirstAdded } else { DefaultAudio::Keep },
            no_fill: !self.settings.fill,
            mkvmerge_available: self.tools.as_ref().is_ok_and(|t| t.mkvmerge.is_some()),
            ..PlanOptions::default()
        }
    }

    /// Rebuild the plan from the analysis and the current options (cheap; after every edit).
    pub fn replan(&mut self) {
        let (Some(a), Some(t), Some(d)) = (&self.analysis, self.info(Slot::Target), self.info(Slot::Donor)) else {
            return;
        };
        self.plan = Some(Plan::build(t, &[(a, d)], &self.plan_options()).map_err(|e| format!("{e:#}")));
        self.result = None;
    }

    pub fn can_analyze(&self) -> bool {
        !self.busy() && self.tools.is_ok() && self.info(Slot::Target).is_some() && self.info(Slot::Donor).is_some()
    }

    pub fn can_mux(&self) -> bool {
        !self.busy() && matches!(self.plan, Some(Ok(_)))
    }

    pub fn start_analysis(&mut self) {
        if !self.can_analyze() {
            return;
        }
        let (Ok(tools), Some(t), Some(d)) =
            (self.tools.clone(), self.info(Slot::Target).cloned(), self.info(Slot::Donor).cloned())
        else {
            return;
        };
        let opts = AnalyzeOptions { dub_track: self.dub_track, ..AnalyzeOptions::default() };
        self.invalidate();
        self.phase = Phase::Analyzing;
        let p = self.progress();
        std::thread::spawn(move || {
            let msg = match analyze::analyze(&tools, &t, &d, &opts, &p) {
                Ok(a) => Msg::Analyzed(Box::new(a)),
                Err(e) => Msg::Failed(format!("{e:#}")),
            };
            p.send(msg);
        });
    }

    /// Mux button: confirm first if the output exists.
    pub fn ask_mux(&mut self) {
        if let Some(Ok(p)) = &self.plan {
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
        let (Ok(tools), Some(Ok(plan)), Some(t), Some(d)) =
            (self.tools.clone(), self.plan.clone(), self.info(Slot::Target).cloned(), self.info(Slot::Donor).cloned())
        else {
            return;
        };
        let opts = MuxOptions { threshold_ms: self.settings.threshold_ms, force, ..MuxOptions::default() };
        self.phase = Phase::Muxing;
        self.verify_live.clear();
        self.result = None;
        let p = self.progress();
        std::thread::spawn(move || {
            let msg = match pipeline::mux_and_verify(&tools, &plan, &t, std::slice::from_ref(&d), &opts, &p) {
                Ok(r) => Msg::Muxed(Box::new(r)),
                Err(e) => Msg::Failed(format!("{e:#}")),
            };
            p.send(msg);
        });
    }

    fn progress(&mut self) -> ChanProgress {
        self.cancel = Arc::new(AtomicBool::new(false));
        self.stage.clear();
        self.fraction = 0.0;
        ChanProgress { tx: self.tx.clone(), ctx: self.ctx.clone(), cancel: self.cancel.clone() }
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
            Msg::Event(Event::Stage(s)) => {
                self.log(LogKind::Normal, format!("• {s}"));
                self.stage = s;
                self.fraction = 0.0;
            }
            Msg::Event(Event::Fraction(f)) => self.fraction = f,
            Msg::Event(Event::Info(s)) => self.log(LogKind::Dim, format!("  {s}")),
            Msg::Event(Event::Probe(p)) => {
                if self.phase == Phase::Muxing {
                    self.verify_live.push(p)
                } else {
                    self.live.push(p)
                }
            }
            Msg::Probed(slot, path, r) => {
                // Ignore results for a path that has changed since.
                let current = match slot {
                    Slot::Target => &self.target,
                    Slot::Donor => &self.donor,
                };
                if Path::new(current.trim()) != path {
                    return;
                }
                let name = if slot == Slot::Target { "target" } else { "donor" };
                match &r {
                    Ok(m) => self.log(LogKind::Dim, format!("{name}: {}", report::media_line(m))),
                    Err(e) => self.log(LogKind::Bad, format!("{name}: {e}")),
                }
                match slot {
                    Slot::Target => self.target_info = Some(r),
                    Slot::Donor => self.donor_info = Some(r),
                }
            }
            Msg::Analyzed(a) => {
                self.phase = Phase::Idle;
                self.stage = "analysis done".into();
                self.fraction = 1.0;
                for l in report::analysis_lines(&a) {
                    let kind = if l.starts_with("warning") { LogKind::Warn } else { LogKind::Normal };
                    self.log(kind, l);
                }
                self.analysis = Some(*a);
                self.replan();
                match &self.plan {
                    Some(Err(e)) => {
                        let e = format!("plan: {e}");
                        self.log(LogKind::Warn, e)
                    }
                    _ => self.log(LogKind::Good, "Analysis done. Check the plan, then Mux + verify.".into()),
                }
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
                self.stage = if r.pass { "done: verified".into() } else { "done: verification failed".into() };
                self.result = Some(*r);
            }
            Msg::Failed(e) => {
                self.phase = Phase::Idle;
                let cancelled = e == "cancelled";
                self.stage = if cancelled { "cancelled".into() } else { "failed".into() };
                self.log(if cancelled { LogKind::Warn } else { LogKind::Bad }, e);
            }
        }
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
        let (dropped, pos) = ctx.input(|i| {
            (i.raw.dropped_files.iter().filter_map(|f| f.path.clone()).collect::<Vec<_>>(), i.pointer.hover_pos())
        });
        if !dropped.is_empty() {
            self.dropped(dropped, pos);
        }
        crate::ui::draw(ctx, self);
        crate::smoke::Smoke::step(self, ctx);
        if self.busy() {
            // Fractions arrive often; a steady repaint keeps the progress bar smooth without spinning.
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        eframe::set_value(storage, STORAGE_KEY, &self.settings);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app() -> App {
        let mut a = App::with(egui::Context::default(), Settings::default(), None, None);
        // No ffmpeg in unit tests: probing is skipped, paths are still assigned.
        a.tools = Err("no tools in tests".into());
        a
    }

    #[test]
    fn two_dropped_files_fill_target_then_donor() {
        let mut a = app();
        a.dropped(vec!["/m/target.mkv".into(), "/m/donor.mp4".into()], None);
        assert_eq!((a.target.as_str(), a.donor.as_str()), ("/m/target.mkv", "/m/donor.mp4"));
    }

    #[test]
    fn a_file_dropped_on_a_row_goes_there() {
        let mut a = app();
        a.drop_rects = [
            Some(egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(100.0, 50.0))),
            Some(egui::Rect::from_min_size(egui::pos2(0.0, 60.0), egui::vec2(100.0, 50.0))),
        ];
        a.dropped(vec!["/m/donor.mp4".into()], Some(egui::pos2(10.0, 80.0)));
        assert_eq!((a.target.as_str(), a.donor.as_str()), ("", "/m/donor.mp4"));
        // Off the rows: the first empty slot.
        a.dropped(vec!["/m/target.mkv".into()], Some(egui::pos2(500.0, 500.0)));
        assert_eq!(a.target, "/m/target.mkv");
    }

    #[test]
    fn nothing_starts_without_probed_files() {
        let mut a = app();
        a.target = "/m/target.mkv".into();
        a.start_analysis();
        a.ask_mux();
        assert_eq!(a.phase, Phase::Idle);
        assert!(!a.can_analyze() && !a.can_mux());
    }

    #[test]
    fn options_map_to_the_plan() {
        let mut a = app();
        a.lang = " German ".into();
        a.nudge_ms = 40.0;
        a.settings.codec = 3;
        a.settings.fill = false;
        let o = a.plan_options();
        assert_eq!(o.donors[0].names[0].2.language.as_deref(), Some("German"));
        assert!((o.donors[0].nudge - 0.040).abs() < 1e-12);
        assert_eq!(o.codec, Some(Codec::Aac));
        assert!(o.no_fill && o.output.is_none());
    }
}
