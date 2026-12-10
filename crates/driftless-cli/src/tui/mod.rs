//! Terminal UI: pick files, analyze with a live offset plot, adjust options, confirm, mux, and
//! read the verification. All work runs on a worker thread through the same core pipeline as the
//! CLI; the UI only renders events.

mod picker;
mod ui;

use anyhow::Result;
use driftless_core::analyze::{self, Analysis, AnalyzeOptions, Probe};
use driftless_core::pipeline::{self, MuxOptions, MuxResult};
use driftless_core::plan::{ALL_TRACKS, DefaultAudio, DonorOptions, Kind, TrackNames};
use driftless_core::probe::MediaInfo;
use driftless_core::{Codec, Event, Plan, PlanOptions, Progress, Tools, probe};
use picker::Picker;
use ratatui::crossterm::event::{self, Event as TermEvent, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Duration;

/// Editable fields, in focus order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    Target,
    Donor,
    Output,
    Lang,
    DubTrack,
    Codec,
    Nudge,
    Default,
    Linear,
    Fill,
    Threshold,
}

const FIELDS: [Field; 11] = [
    Field::Target,
    Field::Donor,
    Field::Output,
    Field::Lang,
    Field::DubTrack,
    Field::Codec,
    Field::Nudge,
    Field::Default,
    Field::Linear,
    Field::Fill,
    Field::Threshold,
];

const CODECS: [&str; 7] = ["auto", "copy", "flac", "aac", "ac3", "eac3", "opus"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Idle,
    Analyzing,
    Muxing,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChartMode {
    /// Deviation from the linear fit in ms (shows edit steps).
    Residual,
    /// Raw offset curve, target minus donor time in seconds.
    Offset,
}

pub enum Popup {
    Picker(Picker),
    Confirm { overwrite: bool },
    Help,
}

/// Messages from worker threads.
enum Msg {
    Event(Event),
    Probed(Field, Result<MediaInfo, String>),
    Analyzed(Box<Analysis>),
    Muxed(Box<MuxResult>),
    Failed(String),
}

struct ChanProgress {
    tx: Sender<Msg>,
    cancel: Arc<AtomicBool>,
}

impl Progress for ChanProgress {
    fn event(&self, e: Event) {
        let _ = self.tx.send(Msg::Event(e));
    }
    fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum LogKind {
    Normal,
    Dim,
    Good,
    Warn,
    Bad,
}

pub struct App {
    pub tools: Option<Tools>,
    pub focus: usize,
    pub target: String,
    pub donor: String,
    pub output: String,
    pub lang: String,
    pub dub_track: String,
    pub codec: usize,
    pub nudge: String,
    pub default: bool,
    pub linear: bool,
    pub fill: bool,
    pub threshold: String,
    pub target_info: Option<Result<MediaInfo, String>>,
    pub donor_info: Option<Result<MediaInfo, String>>,
    pub phase: Phase,
    pub stage: String,
    pub fraction: f64,
    /// Live probes of the running (or last) analysis / verification.
    pub live: Vec<Probe>,
    pub verify_live: Vec<Probe>,
    pub analysis: Option<Analysis>,
    pub plan: Option<Result<Plan, String>>,
    pub result: Option<MuxResult>,
    pub log: Vec<(LogKind, String)>,
    pub popup: Option<Popup>,
    pub chart: ChartMode,
    cancel: Arc<AtomicBool>,
    quit_when_idle: bool,
    quit: bool,
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
}

pub fn run(target: Option<PathBuf>, donor: Option<PathBuf>) -> Result<()> {
    let mut app = App::new(target, donor);
    match Tools::locate() {
        Ok(t) => app.tools = Some(t),
        Err(e) => app.log(LogKind::Bad, format!("{e:#}")),
    }
    if !app.target.is_empty() {
        app.probe(Field::Target);
    }
    if !app.donor.is_empty() {
        app.probe(Field::Donor);
    }
    if app.target.is_empty() {
        app.log(LogKind::Dim, "Pick the target (video to keep) and the donor (carries the dub), then F5.".into());
    }

    let mut terminal = ratatui::init();
    let res = (|| -> Result<()> {
        while !app.quit {
            terminal.draw(|f| ui::draw(f, &mut app))?;
            while let Ok(m) = app.rx.try_recv() {
                app.handle_msg(m);
            }
            if event::poll(Duration::from_millis(50))? {
                if let TermEvent::Key(k) = event::read()? {
                    if k.kind == KeyEventKind::Press {
                        app.handle_key(k);
                    }
                }
            }
        }
        Ok(())
    })();
    ratatui::restore();
    res
}

impl App {
    fn new(target: Option<PathBuf>, donor: Option<PathBuf>) -> Self {
        let (tx, rx) = channel();
        App {
            tools: None,
            focus: 0,
            target: target.map(|p| p.display().to_string()).unwrap_or_default(),
            donor: donor.map(|p| p.display().to_string()).unwrap_or_default(),
            output: String::new(),
            lang: String::new(),
            dub_track: String::new(),
            codec: 0,
            nudge: "0".into(),
            default: false,
            linear: false,
            fill: true,
            threshold: "40".into(),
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
            popup: None,
            chart: ChartMode::Residual,
            cancel: Arc::new(AtomicBool::new(false)),
            quit_when_idle: false,
            quit: false,
            tx,
            rx,
        }
    }
}

impl App {
    pub fn field(&self) -> Field {
        FIELDS[self.focus]
    }

    pub fn codec_name(&self) -> &'static str {
        CODECS[self.codec]
    }

    fn log(&mut self, kind: LogKind, s: String) {
        self.log.push((kind, s));
        if self.log.len() > 500 {
            self.log.drain(..100);
        }
    }

    fn busy(&self) -> bool {
        self.phase != Phase::Idle
    }

    fn text_mut(&mut self, f: Field) -> Option<&mut String> {
        Some(match f {
            Field::Target => &mut self.target,
            Field::Donor => &mut self.donor,
            Field::Output => &mut self.output,
            Field::Lang => &mut self.lang,
            Field::DubTrack => &mut self.dub_track,
            Field::Nudge => &mut self.nudge,
            Field::Threshold => &mut self.threshold,
            _ => return None,
        })
    }

    /// Probe a path field in the background.
    fn probe(&mut self, f: Field) {
        let path = PathBuf::from(if f == Field::Target { self.target.trim() } else { self.donor.trim() });
        if f == Field::Target {
            self.target_info = None
        } else {
            self.donor_info = None
        }
        self.analysis = None;
        self.plan = None;
        self.result = None;
        if path.as_os_str().is_empty() {
            return;
        }
        let Some(tools) = self.tools.clone() else { return };
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let r = probe(&tools, &path).map_err(|e| format!("{e:#}"));
            let _ = tx.send(Msg::Probed(f, r));
        });
    }

    fn plan_options(&self) -> Result<PlanOptions, String> {
        let nudge: f64 = self.nudge.trim().parse().map_err(|_| "nudge must be a number (ms)".to_string())?;
        let dub_track = match self.dub_track.trim() {
            "" | "auto" => None,
            s => Some(s.parse().map_err(|_| "dub track must be a number".to_string())?),
        };
        let language = Some(self.lang.trim()).filter(|s| !s.is_empty()).map(String::from);
        let names = vec![(Kind::Audio, ALL_TRACKS, TrackNames { language, title: None })];
        Ok(PlanOptions {
            output: Some(self.output.trim()).filter(|s| !s.is_empty()).map(PathBuf::from),
            donors: vec![DonorOptions {
                audio: dub_track.map(|t| vec![t]),
                subs: vec![],
                names,
                nudge: nudge / 1000.0,
                segment_nudges: vec![],
                linear: self.linear,
            }],
            codec: Codec::parse(self.codec_name()),
            default_audio: if self.default { DefaultAudio::FirstAdded } else { DefaultAudio::Keep },
            no_fill: !self.fill,
            mkvmerge_available: self.tools.as_ref().is_some_and(|t| t.mkvmerge.is_some()),
            ..PlanOptions::default()
        })
    }

    /// Rebuild the plan from the analysis and the current options (cheap; on every edit).
    fn replan(&mut self) {
        let (Some(a), Some(Ok(t)), Some(Ok(d))) = (&self.analysis, &self.target_info, &self.donor_info) else {
            return;
        };
        self.plan = Some(self.plan_options().and_then(|o| Plan::build(t, &[(a, d)], &o).map_err(|e| format!("{e:#}"))));
        self.result = None;
    }

    fn start_analysis(&mut self) {
        if self.busy() {
            return;
        }
        let (Some(tools), Some(Ok(t)), Some(Ok(d))) = (self.tools.clone(), &self.target_info, &self.donor_info) else {
            self.log(LogKind::Warn, "Pick a target and a donor first (both must probe without error).".into());
            return;
        };
        let (t, d) = (t.clone(), d.clone());
        let opts = match self.plan_options() {
            Ok(o) => AnalyzeOptions {
                dub_track: o.donors.first().and_then(|d| d.audio.as_ref()).and_then(|a| a.first().copied()),
                ..AnalyzeOptions::default()
            },
            Err(e) => return self.log(LogKind::Warn, e),
        };
        self.phase = Phase::Analyzing;
        self.live.clear();
        self.verify_live.clear();
        self.analysis = None;
        self.plan = None;
        self.result = None;
        self.cancel = Arc::new(AtomicBool::new(false));
        let p = ChanProgress { tx: self.tx.clone(), cancel: self.cancel.clone() };
        std::thread::spawn(move || {
            let msg = match analyze::analyze(&tools, &t, &d, &opts, &p) {
                Ok(a) => Msg::Analyzed(Box::new(a)),
                Err(e) => Msg::Failed(format!("{e:#}")),
            };
            let _ = p.tx.send(msg);
        });
    }

    fn ask_mux(&mut self) {
        if self.busy() {
            return;
        }
        match &self.plan {
            Some(Ok(p)) => self.popup = Some(Popup::Confirm { overwrite: p.output.exists() }),
            Some(Err(e)) => {
                let e = e.clone();
                self.log(LogKind::Warn, format!("plan is invalid: {e}"))
            }
            None => self.log(LogKind::Warn, "Analyze first (F5).".into()),
        }
    }

    fn start_mux(&mut self, force: bool) {
        let (Some(tools), Some(Ok(plan)), Some(Ok(t)), Some(Ok(d))) =
            (self.tools.clone(), &self.plan, &self.target_info, &self.donor_info)
        else {
            return;
        };
        let threshold_ms = self.threshold.trim().parse().unwrap_or(40.0);
        let (plan, t, d) = (plan.clone(), t.clone(), d.clone());
        let opts = MuxOptions { threshold_ms, force, ..MuxOptions::default() };
        self.phase = Phase::Muxing;
        self.verify_live.clear();
        self.result = None;
        self.cancel = Arc::new(AtomicBool::new(false));
        let p = ChanProgress { tx: self.tx.clone(), cancel: self.cancel.clone() };
        std::thread::spawn(move || {
            let msg = match pipeline::mux_and_verify(&tools, &plan, &t, std::slice::from_ref(&d), &opts, &p) {
                Ok(r) => Msg::Muxed(Box::new(r)),
                Err(e) => Msg::Failed(format!("{e:#}")),
            };
            let _ = p.tx.send(msg);
        });
    }

    fn handle_msg(&mut self, m: Msg) {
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
            Msg::Probed(f, r) => {
                let name = if f == Field::Target { "target" } else { "donor" };
                match &r {
                    Ok(m) => self.log(LogKind::Dim, format!("{name}: {}", driftless_core::report::media_line(m))),
                    Err(e) => self.log(LogKind::Bad, format!("{name}: {e}")),
                }
                // Ignore results for a path that has changed since.
                let current = if f == Field::Target { &self.target } else { &self.donor };
                if r.as_ref().is_ok_and(|m| m.path.as_path() != std::path::Path::new(current.trim())) {
                    return;
                }
                if f == Field::Target { self.target_info = Some(r) } else { self.donor_info = Some(r) }
            }
            Msg::Analyzed(a) => {
                self.phase = Phase::Idle;
                self.stage = "analysis done".into();
                self.fraction = 1.0;
                for l in driftless_core::report::analysis_lines(&a) {
                    let kind = if l.starts_with("warning") { LogKind::Warn } else { LogKind::Normal };
                    self.log(kind, l);
                }
                self.analysis = Some(*a);
                self.replan();
                if let Some(Err(e)) = &self.plan {
                    let e = e.clone();
                    self.log(LogKind::Warn, format!("plan: {e}"));
                } else {
                    self.log(LogKind::Good, "Analysis done. Adjust options if needed, then F6 to mux.".into());
                }
                self.done_job();
            }
            Msg::Muxed(r) => {
                self.phase = Phase::Idle;
                self.fraction = 1.0;
                for l in driftless_core::report::verification_lines(&r.verification) {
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
                self.done_job();
            }
            Msg::Failed(e) => {
                self.phase = Phase::Idle;
                self.stage = if e == "cancelled" { "cancelled".into() } else { "failed".into() };
                self.log(if e == "cancelled" { LogKind::Warn } else { LogKind::Bad }, e);
                self.done_job();
            }
        }
    }

    fn done_job(&mut self) {
        if self.quit_when_idle {
            self.quit = true;
        }
    }

    fn request_quit(&mut self) {
        if self.busy() {
            self.cancel.store(true, Ordering::Relaxed);
            self.quit_when_idle = true;
            self.log(LogKind::Warn, "cancelling, then quitting...".into());
        } else {
            self.quit = true;
        }
    }

    fn handle_key(&mut self, k: KeyEvent) {
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        if ctrl && matches!(k.code, KeyCode::Char('q') | KeyCode::Char('c')) {
            return self.request_quit();
        }
        if let Some(popup) = self.popup.take() {
            return self.handle_popup_key(popup, k);
        }
        match k.code {
            KeyCode::F(1) => self.popup = Some(Popup::Help),
            KeyCode::F(5) => self.start_analysis(),
            KeyCode::F(6) => self.ask_mux(),
            KeyCode::F(3) => {
                self.chart = if self.chart == ChartMode::Residual { ChartMode::Offset } else { ChartMode::Residual }
            }
            KeyCode::F(2) => self.open_picker(),
            KeyCode::Esc => {
                if self.busy() {
                    self.cancel.store(true, Ordering::Relaxed);
                    self.log(LogKind::Warn, "cancelling...".into());
                }
            }
            KeyCode::Tab | KeyCode::Down => self.move_focus(1),
            KeyCode::BackTab | KeyCode::Up => self.move_focus(FIELDS.len() - 1),
            _ => self.edit_field(k, ctrl),
        }
    }

    fn move_focus(&mut self, by: usize) {
        let left = self.field();
        self.focus = (self.focus + by) % FIELDS.len();
        self.commit(left);
    }

    /// A field lost focus or was confirmed: probe paths, re-plan options.
    fn commit(&mut self, f: Field) {
        match f {
            Field::Target => {
                if self.target_info.as_ref().and_then(|r| r.as_ref().ok()).map(|m| m.path.clone())
                    != Some(PathBuf::from(self.target.trim()))
                {
                    self.probe(Field::Target);
                }
            }
            Field::Donor => {
                if self.donor_info.as_ref().and_then(|r| r.as_ref().ok()).map(|m| m.path.clone())
                    != Some(PathBuf::from(self.donor.trim()))
                {
                    self.probe(Field::Donor);
                }
            }
            _ => self.replan(),
        }
    }

    fn edit_field(&mut self, k: KeyEvent, ctrl: bool) {
        let f = self.field();
        match (f, k.code) {
            (Field::Codec, KeyCode::Enter | KeyCode::Char(' ') | KeyCode::Right) => {
                self.codec = (self.codec + 1) % CODECS.len();
                self.replan();
            }
            (Field::Codec, KeyCode::Left) => {
                self.codec = (self.codec + CODECS.len() - 1) % CODECS.len();
                self.replan();
            }
            (Field::Default, KeyCode::Enter | KeyCode::Char(' ')) => {
                self.default = !self.default;
                self.replan();
            }
            (Field::Linear, KeyCode::Enter | KeyCode::Char(' ')) => {
                self.linear = !self.linear;
                self.replan();
            }
            (Field::Fill, KeyCode::Enter | KeyCode::Char(' ')) => {
                self.fill = !self.fill;
                self.replan();
            }
            (Field::Target | Field::Donor | Field::Output, KeyCode::Enter)
                if self.text_mut(f).is_some_and(|s| s.trim().is_empty()) =>
            {
                self.open_picker()
            }
            (_, KeyCode::Enter) => self.commit(f),
            (_, KeyCode::Backspace) => {
                if let Some(s) = self.text_mut(f) {
                    s.pop();
                }
            }
            (_, KeyCode::Char('u')) if ctrl => {
                if let Some(s) = self.text_mut(f) {
                    s.clear();
                }
            }
            (_, KeyCode::Char(c)) if !ctrl => {
                if let Some(s) = self.text_mut(f) {
                    s.push(c);
                }
            }
            _ => {}
        }
    }

    fn open_picker(&mut self) {
        let f = match self.field() {
            f @ (Field::Target | Field::Donor | Field::Output) => f,
            _ => Field::Target,
        };
        let current = match f {
            Field::Target => self.target.clone(),
            Field::Donor => self.donor.clone(),
            _ => self.output.clone(),
        };
        let start = PathBuf::from(current.trim());
        let start = if start.is_dir() {
            start
        } else {
            start
                .parent()
                .filter(|p| p.is_dir())
                .map(|p| p.to_path_buf())
                .or_else(|| PathBuf::from(self.target.trim()).parent().filter(|p| p.is_dir()).map(|p| p.to_path_buf()))
                .unwrap_or_else(|| std::env::current_dir().unwrap_or_default())
        };
        self.popup = Some(Popup::Picker(Picker::new(f, start)));
    }

    fn handle_popup_key(&mut self, popup: Popup, k: KeyEvent) {
        match popup {
            Popup::Help => {}
            Popup::Confirm { overwrite } => match k.code {
                KeyCode::Char('y') | KeyCode::Char('Y') | KeyCode::Enter => self.start_mux(overwrite),
                _ => self.log(LogKind::Dim, "mux not started".into()),
            },
            Popup::Picker(mut p) => match p.key(k) {
                picker::Outcome::Open => self.popup = Some(Popup::Picker(p)),
                picker::Outcome::Cancel => {}
                picker::Outcome::Chosen(path) => {
                    let s = path.display().to_string();
                    match p.field {
                        Field::Target => self.target = s,
                        Field::Donor => self.donor = s,
                        _ => {
                            // A folder was chosen: keep the planned file name.
                            let file = self
                                .plan
                                .as_ref()
                                .and_then(|p| p.as_ref().ok())
                                .and_then(|p| p.output.file_name().map(|n| n.to_os_string()))
                                .unwrap_or_else(|| "output.mkv".into());
                            self.output = path.join(file).display().to_string();
                        }
                    }
                    self.commit(p.field);
                    // Move on to the next empty file field.
                    if p.field == Field::Target && self.donor.trim().is_empty() {
                        self.focus = 1;
                    }
                }
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::backend::TestBackend;
    use ratatui::crossterm::event::KeyEvent;

    fn screen(app: &mut App) -> String {
        let mut t = ratatui::Terminal::new(TestBackend::new(140, 45)).unwrap();
        t.draw(|f| ui::draw(f, app)).unwrap();
        let buf = t.backend().buffer().clone();
        (0..buf.area.height)
            .map(|y| (0..buf.area.width).map(|x| buf[(x, y)].symbol().to_string()).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn key(app: &mut App, code: KeyCode) {
        app.handle_key(KeyEvent::new(code, KeyModifiers::NONE));
    }

    #[test]
    fn renders_empty_state_with_hints() {
        let mut app = App::new(None, None);
        let s = screen(&mut app);
        for want in ["Target", "Donor", "Output", "Codec", "F5", "analyze", "offset vs coarse line", "idle"] {
            assert!(s.contains(want), "missing {want:?} in\n{s}");
        }
    }

    #[test]
    fn editing_cycling_and_focus() {
        let mut app = App::new(None, None);
        for c in "abc".chars() {
            key(&mut app, KeyCode::Char(c));
        }
        assert_eq!(app.target, "abc");
        key(&mut app, KeyCode::Backspace);
        assert_eq!(app.target, "ab");
        while app.field() != Field::Codec {
            key(&mut app, KeyCode::Tab);
        }
        key(&mut app, KeyCode::Right);
        assert_eq!(app.codec_name(), "copy");
        key(&mut app, KeyCode::Left);
        key(&mut app, KeyCode::Left);
        assert_eq!(app.codec_name(), "opus");
        assert!(screen(&mut app).contains("opus"));
    }

    #[test]
    fn picker_and_help_popups() {
        let mut app = App::new(None, None);
        key(&mut app, KeyCode::F(2));
        assert!(matches!(app.popup, Some(Popup::Picker(_))));
        assert!(screen(&mut app).contains("pick target"));
        key(&mut app, KeyCode::Esc);
        assert!(app.popup.is_none());
        key(&mut app, KeyCode::F(1));
        assert!(screen(&mut app).contains("Actions"));
        key(&mut app, KeyCode::Char('x'));
        assert!(app.popup.is_none());
    }

    #[test]
    fn mux_without_analysis_only_warns() {
        let mut app = App::new(None, None);
        key(&mut app, KeyCode::F(6));
        assert!(app.popup.is_none());
        assert!(app.log.iter().any(|(_, l)| l.contains("Analyze first")));
    }
}
