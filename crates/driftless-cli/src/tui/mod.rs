//! Terminal UI, derived from the GUI: the same three steps (sources → analysis → output and verify)
//! over the same shared session (`driftless_core::session`), the step panel on the left, a playhead
//! strip where the GUI has its player, and the timeline below it. Everything works by key (shown in
//! the footer) and by mouse (clicks on rows, buttons, steps and key chips; click, drag and scroll in
//! the timeline). Pasting or dropping file paths adds files.

mod draw;
mod panel;
mod picker;
mod theme;

use anyhow::Result;
use driftless_core::Tools;
use driftless_core::analyze::SegmentOptions;
use driftless_core::fit::DriftMode;
use driftless_core::lang;
use driftless_core::plan::{ALL_TRACKS, Kind};
use driftless_core::session::{self, DefaultPick, Mode, Session, Settings, Step, Update};
use panel::{Act, Adv, Item, Row};
use picker::{Picker, Purpose};
use ratatui::crossterm::event::{
    self, DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture, Event as TermEvent,
    KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use ratatui::crossterm::execute;
use ratatui::layout::Rect;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

/// Points of the level lanes.
const LEVEL_POINTS: usize = 2000;

/// Something clickable on screen, recorded while drawing.
#[derive(Clone, Debug, PartialEq)]
pub enum Hit {
    /// Act as if this key was pressed.
    Key(KeyCode),
    /// A panel row's item: move the cursor there, then press `key` (`None`: the item's default).
    Row(usize, Option<KeyCode>),
    /// The timeline's plot area (x maps to time).
    Timeline,
    /// The drift viewer of the timeline: shows this donor.
    FocusDonor(usize),
    /// An entry of the open popup's list.
    Popup(usize),
}

/// A field being typed into.
#[derive(Clone, Debug, PartialEq)]
pub enum EditTarget {
    Output,
    Nudge(usize, Option<usize>),
    Threshold,
    Title(Option<usize>, Kind, usize),
}

pub struct Edit {
    pub target: EditTarget,
    pub buf: String,
}

pub enum Popup {
    Picker(Picker),
    Confirm,
    Help,
    Log,
    /// The files a batch row can take, per donor folder (and leaving it out).
    Pair {
        row: usize,
        sel: usize,
    },
    /// Language list with a filter: (target of the name, filter, selection).
    Lang {
        donor: Option<usize>,
        kind: Kind,
        track: usize,
        filter: String,
        sel: usize,
    },
}

/// A loaded level: whose (`None`: the target's), the points, the duration they cover.
type LevelMsg = (Option<usize>, Vec<f32>, f64);

/// Timeline levels loaded in the background (from the analysis cache).
#[derive(Default)]
pub struct Levels {
    pub target: Option<Vec<f32>>,
    /// Per session donor: level over the donor's own time, and that duration.
    pub donors: Vec<(usize, Vec<f32>, f64)>,
    rx: Option<Receiver<LevelMsg>>,
}

/// A press in the timeline: where, and whether it has become a drag.
#[derive(Clone, Copy)]
struct Drag {
    col: u16,
    view: (f64, f64),
    moved: bool,
}

pub struct App {
    pub s: Session,
    /// Panel rows of the last frame (the key handler works on what is shown).
    pub rows: Vec<Row>,
    /// Index into the navigable items of `rows`, and that item (kept across rebuilds).
    pub cursor: usize,
    pub cursor_item: Option<Item>,
    pub scroll: usize,
    /// The panel scrolls to keep the cursor in view (off after a wheel scroll, on again by key).
    pub follow: bool,
    pub playhead: f64,
    /// Visible timeline range (seconds).
    pub view: (f64, f64),
    /// The strip's nudge works on the segment at the playhead (else on the whole dub).
    pub nudge_segment: bool,
    /// Donors whose segment list is open in the analysis step.
    pub expanded: Vec<usize>,
    pub more_options: bool,
    /// The analysis settings card is open.
    pub analysis_open: bool,
    pub show_checks: bool,
    pub popup: Option<Popup>,
    pub edit: Option<Edit>,
    pub levels: Levels,
    /// Clickable areas of the last frame, and the timeline's plot area.
    pub hits: Vec<(Rect, Hit)>,
    pub plot: Rect,
    /// A short message in the footer (what a key did, why nothing happened).
    pub toast: Option<(String, Instant)>,
    drag: Option<Drag>,
    quit_when_idle: bool,
    quit: bool,
}

pub fn run(files: Vec<PathBuf>) -> Result<()> {
    let tools = Tools::locate().map_err(|e| format!("{e:#}"));
    let mut app = App::new(tools, load_settings());
    app.s.run_checks(Vec::new);
    // Folders as arguments: folders mode (target folder, then donor folders).
    if !files.is_empty() && files.iter().all(|f| f.is_dir()) {
        app.s.mode = Mode::Batch;
        app.add_folders(files);
    } else {
        app.s.add_files(files);
    }

    let mut terminal = ratatui::init();
    let _ = execute!(std::io::stdout(), EnableMouseCapture, EnableBracketedPaste);
    let res = (|| -> Result<()> {
        while !app.quit {
            app.tick();
            terminal.draw(|f| draw::draw(f, &mut app))?;
            if event::poll(Duration::from_millis(60))? {
                // Take everything that is queued before drawing again (mouse moves come in bursts).
                loop {
                    app.event(event::read()?);
                    if app.quit || !event::poll(Duration::ZERO)? {
                        break;
                    }
                }
            }
        }
        Ok(())
    })();
    let _ = execute!(std::io::stdout(), DisableMouseCapture, DisableBracketedPaste);
    ratatui::restore();
    save_settings(&app.s.settings);
    res
}

fn settings_path() -> Option<PathBuf> {
    dirs::config_dir().map(|d| d.join("driftless").join("tui.json"))
}

fn load_settings() -> Settings {
    settings_path()
        .and_then(|p| std::fs::read(p).ok())
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

fn save_settings(s: &Settings) {
    if let (Some(p), Ok(json)) = (settings_path(), serde_json::to_vec_pretty(s)) {
        if let Some(dir) = p.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(p, json);
    }
}

impl App {
    pub fn new(tools: Result<Tools, String>, settings: Settings) -> Self {
        App {
            s: Session::new(tools, settings, Arc::new(|| {})),
            rows: vec![],
            cursor: 0,
            cursor_item: None,
            scroll: 0,
            follow: true,
            playhead: 0.0,
            view: (0.0, 0.0),
            nudge_segment: false,
            expanded: vec![],
            more_options: false,
            analysis_open: false,
            show_checks: false,
            popup: None,
            edit: None,
            levels: Levels::default(),
            hits: vec![],
            plot: Rect::default(),
            toast: None,
            drag: None,
            quit_when_idle: false,
            quit: false,
        }
    }

    fn toast(&mut self, s: impl Into<String>) {
        self.toast = Some((s.into(), Instant::now()));
    }

    /// Worker messages and background levels; quit once a cancelled job has ended.
    fn tick(&mut self) {
        for u in self.s.pump() {
            match u {
                Update::TargetProbed => {
                    let d = self.s.duration();
                    self.view = (0.0, d);
                    self.playhead = self.playhead.min(d);
                    self.levels = Levels::default();
                }
                Update::AnalysisDone => self.load_levels(),
                Update::Failed { cancelled: false } => self.popup = Some(Popup::Log),
                _ => {}
            }
        }
        if let Some(rx) = &self.levels.rx {
            while let Ok((who, v, dur)) = rx.try_recv() {
                match who {
                    None => self.levels.target = Some(v),
                    Some(i) => {
                        self.levels.donors.retain(|d| d.0 != i);
                        self.levels.donors.push((i, v, dur));
                    }
                }
            }
        }
        if self.toast.as_ref().is_some_and(|t| t.1.elapsed() > Duration::from_secs(4)) {
            self.toast = None;
        }
        if self.quit_when_idle && !self.s.busy() {
            self.quit = true;
        }
    }

    /// The target's and every analyzed donor's level, from the analysis cache.
    fn load_levels(&mut self) {
        let (Ok(tools), Some(t)) = (self.s.tools.clone(), self.s.target_info().cloned()) else { return };
        let track = self.s.plan_ok().and_then(|p| p.donors.first()).map(|d| d.target_ref_track).unwrap_or(0);
        let jobs: Vec<(usize, driftless_core::MediaInfo, usize)> = self
            .s
            .active_donors()
            .into_iter()
            .filter_map(|i| {
                let d = &self.s.donors[i];
                Some((i, d.src.ok()?.clone(), d.analysis.as_ref()?.dub.track))
            })
            .collect();
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            if let Some((v, dur)) = session::level(&tools, &t, track, LEVEL_POINTS) {
                let _ = tx.send((None, v, dur));
            }
            for (i, d, k) in jobs {
                if let Some((v, dur)) = session::level(&tools, &d, k, LEVEL_POINTS) {
                    if tx.send((Some(i), v, dur)).is_err() {
                        break;
                    }
                }
            }
        });
        self.levels = Levels { rx: Some(rx), ..Levels::default() };
    }

    // ---- state helpers ---------------------------------------------------------------------

    pub fn reachable(&self, step: Step) -> bool {
        match step {
            Step::Sources => true,
            Step::Analysis => self.s.donors.iter().any(|d| d.analysis.is_some()),
            Step::Output => self.s.plan_ok().is_some(),
        }
    }

    fn go(&mut self, step: Step) {
        if self.s.busy() && step != self.s.step {
            self.toast("busy: Esc cancels the running job");
        } else if self.reachable(step) {
            self.s.step = step;
            self.cursor = 0;
            self.cursor_item = None;
            self.scroll = 0;
            self.edit = None;
        } else {
            self.toast(match step {
                Step::Analysis => "analyze first (F5)",
                _ => "needs a valid plan: analyze first",
            });
        }
    }

    /// Analyzed donors in the plan, in order (the strip and the drift viewer cycle through them).
    pub fn analyzed_donors(&self) -> Vec<usize> {
        self.s.active_donors().into_iter().filter(|&i| self.s.donors[i].analysis.is_some()).collect()
    }

    /// The donor the strip's nudge and the drift viewer work on, and the segment when the nudge
    /// applies to the one at the playhead.
    pub fn nudge_focus(&self) -> Option<(usize, Option<usize>)> {
        let ds = self.analyzed_donors();
        let i = if ds.contains(&self.s.focus_donor) { self.s.focus_donor } else { *ds.first()? };
        let seg = if self.nudge_segment { self.s.donors[i].segment_at(self.playhead) } else { None };
        Some((i, seg))
    }

    fn set_playhead(&mut self, t: f64) {
        let d = self.s.duration();
        self.playhead = t.clamp(0.0, d.max(0.0));
        // Keep it in view.
        let span = self.view.1 - self.view.0;
        if span > 0.0 && (self.playhead < self.view.0 || self.playhead > self.view.1) {
            let a = (self.playhead - span / 2.0).clamp(0.0, (d - span).max(0.0));
            self.view = (a, a + span);
        }
    }

    fn zoom(&mut self, factor: f64, around: f64) {
        let d = self.s.duration();
        if d <= 0.0 {
            return;
        }
        let span = ((self.view.1 - self.view.0) * factor).clamp(20.0, d);
        let rel = if self.view.1 > self.view.0 { (around - self.view.0) / (self.view.1 - self.view.0) } else { 0.5 };
        let a = (around - rel * span).clamp(0.0, d - span);
        self.view = (a, a + span);
    }

    fn checks_times(&self) -> Vec<f64> {
        let mut v: Vec<f64> = self.s.checks().iter().filter_map(|c| c.time).collect();
        v.sort_by(f64::total_cmp);
        v
    }

    fn nudge(&mut self, target: Option<(usize, Option<usize>)>, ms: Option<f64>) {
        let Some((i, seg)) = target else {
            self.toast("nothing to nudge: analyze first");
            return;
        };
        if self.s.busy() {
            return;
        }
        let d = &mut self.s.donors[i];
        match ms {
            Some(ms) => d.nudge(seg, ms),
            None => d.reset_nudge(seg),
        }
        let now = d.nudge_of(seg);
        let what = match seg {
            Some(k) => format!("D{} segment {}", i + 1, k + 1),
            None => format!("D{}", i + 1),
        };
        self.s.replan();
        self.toast(format!("nudge {what}: {now:+.0} ms"));
    }

    fn add_paths(&mut self, paths: Vec<PathBuf>) {
        if self.s.busy() {
            self.toast("busy: files can be added when the job is done");
            return;
        }
        let n = paths.len();
        for p in paths {
            if !p.exists() {
                self.toast(format!("not found: {}", p.display()));
                continue;
            }
            self.s.add_files(vec![p]);
        }
        if n > 0 {
            self.go(Step::Sources);
        }
    }

    fn open_picker(&mut self, purpose: Purpose) {
        let start = match purpose {
            Purpose::OutputFolder => self.s.plan_ok().and_then(|p| p.output.parent().map(|d| d.to_path_buf())),
            Purpose::BatchOutFolder => self.s.folders.out_dir.clone().or(self.s.settings.last_dir.clone()),
            _ => self.s.settings.last_dir.clone(),
        }
        .filter(|d| d.is_dir())
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_default();
        self.popup = Some(Popup::Picker(Picker::new(purpose, start)));
    }

    /// One film or whole folders; the mode stays while a job runs.
    fn set_mode(&mut self, mode: Mode) {
        if self.s.mode == mode {
            return;
        }
        if self.s.busy() {
            return self.toast("busy: Esc cancels the running job");
        }
        self.s.mode = mode;
        self.cursor = 0;
        self.cursor_item = None;
        self.scroll = 0;
        self.edit = None;
    }

    fn add_folder(&mut self) {
        if !self.s.busy() {
            self.open_picker(if self.s.folders.targets.is_none() {
                Purpose::TargetFolder
            } else {
                Purpose::DonorFolder
            })
        }
    }

    /// Pasted or dropped in folders mode: the first folder becomes the target folder when none is
    /// set, the rest donor folders (a file stands for its folder).
    fn add_folders(&mut self, paths: Vec<PathBuf>) {
        if self.s.busy() {
            return self.toast("busy: folders can be added when the queue is done");
        }
        for p in paths {
            if !p.exists() {
                self.toast(format!("not found: {}", p.display()));
                continue;
            }
            let dir = if p.is_dir() { p } else { p.parent().map(PathBuf::from).unwrap_or(p) };
            if self.s.folders.targets.is_none() {
                self.s.set_batch_targets(dir);
            } else {
                self.s.add_batch_donors(dir);
            }
        }
    }

    /// The pair the right side shows: the cursor's, else the running one, else the first.
    pub fn selected_pair(&self) -> Option<usize> {
        let rows = &self.s.folders.rows;
        if let Some(Item::Pair(k)) = self.current() {
            return Some(k).filter(|&k| k < rows.len());
        }
        self.s.folders.running().or(if rows.is_empty() { None } else { Some(0) })
    }

    /// The choices of a batch row's popup: (donor folder, file or none, label).
    pub fn pair_choices(&self, row: usize) -> Vec<(usize, Option<PathBuf>, String)> {
        let f = &self.s.folders;
        let Some(r) = f.rows.get(row) else { return vec![] };
        let mut v = vec![];
        for (i, slot) in r.donors.iter().enumerate() {
            let current = slot.as_ref().ok().map(|x| &x.0);
            for file in f.donor_files.get(i).into_iter().flatten() {
                let mark = if current == Some(file) { "●" } else { " " };
                v.push((i, Some(file.clone()), format!("{mark} D{}  {}", i + 1, driftless_core::report::name(file))));
            }
            let mark = if current.is_none() { "●" } else { " " };
            v.push((i, None, format!("{mark} D{}  leave this target out", i + 1)));
        }
        v
    }

    fn choose_pair(&mut self, row: usize, n: usize) {
        if let Some((i, file, _)) = self.pair_choices(row).into_iter().nth(n) {
            self.s.set_row_donor(row, i, file);
        }
    }

    fn run_batch(&mut self) {
        if self.s.can_run_batch() {
            self.s.start_batch();
        } else if self.s.busy() {
            self.toast("busy");
        } else if self.s.folders.donors.is_empty() {
            self.toast("needs a target folder and a donor folder");
        } else {
            self.toast("no pair waits: Pair again reads the folders anew");
        }
    }

    fn ask_mux(&mut self) {
        if self.s.mode == Mode::Batch {
            return self.run_batch();
        }
        if self.s.busy() {
            return;
        }
        if self.s.plan_ok().is_none() {
            self.toast("nothing to mux: analyze first (F5)");
        } else if self.s.output_exists() {
            self.popup = Some(Popup::Confirm);
        } else {
            self.s.start_mux(false);
        }
    }

    fn start_analysis(&mut self) {
        if self.s.can_analyze() {
            self.s.start_analysis();
            self.go(Step::Sources);
        } else if self.s.busy() {
            self.toast("busy");
        } else {
            self.toast("needs a target and a donor with a ticked track");
        }
    }

    fn request_quit(&mut self) {
        if self.s.busy() {
            self.s.cancel();
            self.quit_when_idle = true;
        } else {
            self.quit = true;
        }
    }

    // ---- items -----------------------------------------------------------------------------

    fn nav(&self) -> Vec<(usize, Item)> {
        self.rows
            .iter()
            .enumerate()
            .flat_map(|(r, row)| row.sels.iter().filter(|s| s.nav).map(move |s| (r, s.item.clone())))
            .collect()
    }

    pub fn current(&self) -> Option<Item> {
        self.nav().get(self.cursor).map(|x| x.1.clone())
    }

    /// After the rows were rebuilt: keep the cursor on the same item when it still exists.
    pub fn settle_cursor(&mut self) {
        let nav = self.nav();
        if let Some(it) = &self.cursor_item {
            if let Some(k) = nav.iter().position(|x| &x.1 == it) {
                self.cursor = k;
            }
        }
        self.cursor = self.cursor.min(nav.len().saturating_sub(1));
        self.cursor_item = nav.get(self.cursor).map(|x| x.1.clone());
    }

    fn move_cursor(&mut self, by: isize) {
        let n = self.nav().len();
        if n == 0 {
            return;
        }
        self.cursor = (self.cursor as isize + by).clamp(0, n as isize - 1) as usize;
        self.cursor_item = self.nav().get(self.cursor).map(|x| x.1.clone());
        self.strip_follows_cursor();
    }

    /// A nudge row under the cursor points the strip (whose nudge `- + 0` change) at it: that
    /// donor, and for a segment row that segment (the playhead moves into it).
    fn strip_follows_cursor(&mut self) {
        match self.cursor_item.clone() {
            Some(Item::Nudge(i, None)) => {
                self.s.focus_donor = i;
                self.nudge_segment = false;
            }
            Some(Item::Nudge(i, Some(k))) => {
                self.s.focus_donor = i;
                self.nudge_segment = true;
                let seg = self.s.donors.get(i).and_then(|d| d.analysis.as_ref()).and_then(|a| a.segments.get(k));
                if let Some(sg) = seg.map(|s| (s.start, s.end)) {
                    if self.playhead < sg.0 || self.playhead >= sg.1 {
                        self.set_playhead(sg.0);
                    }
                }
            }
            _ => {}
        }
    }

    /// Enter (and clicks) on an item.
    fn activate(&mut self, it: Item) {
        let busy = self.s.busy();
        match it {
            Item::File(_) => self.toast("Del removes this file"),
            Item::Track(..)
            | Item::Drift(_)
            | Item::AnalysisSettings
            | Item::Fill
            | Item::Strict
            | Item::KeepFailed
            | Item::DropChapters
            | Item::DropAttachments => self.toggle(it),
            Item::AddFile => {
                if !busy {
                    self.open_picker(if self.s.target.is_none() { Purpose::Target } else { Purpose::Donor })
                }
            }
            Item::Act(a) => self.act(a),
            Item::Folder(_) => self.toast("Del removes this folder"),
            Item::HideNotice(_) => self.toggle(it),
            Item::AddFolder => self.add_folder(),
            Item::OutDir if !busy => self.open_picker(Purpose::BatchOutFolder),
            Item::BatchNames(i) if !busy => self.edit_title(Some(i), Kind::Audio, ALL_TRACKS),
            Item::Pair(k) if !busy => {
                if self.s.folders.rows.get(k).is_some_and(|r| !r.donors.is_empty()) {
                    self.popup = Some(Popup::Pair { row: k, sel: 0 });
                } else {
                    self.toast("add a donor folder first");
                }
            }
            Item::Nudge(i, seg) if !busy => {
                let v = self.s.donors.get(i).map(|d| d.nudge_of(seg)).unwrap_or(0.0);
                self.edit = Some(Edit { target: EditTarget::Nudge(i, seg), buf: format!("{v:.0}") });
            }
            Item::Segments(i) => {
                if let Some(k) = self.expanded.iter().position(|&x| x == i) {
                    self.expanded.remove(k);
                } else {
                    self.expanded.push(i);
                }
            }
            Item::Check(n) => {
                if let Some(c) = self.s.checks().get(n) {
                    if let (Some(t), Some(start)) = (c.time, c.start()) {
                        let d = self.s.duration();
                        self.view = ((t - 90.0).max(0.0), (t + 90.0).min(d));
                        self.set_playhead(start);
                        self.s.focus_donor = c.donor;
                    }
                }
            }
            Item::OutFile if !busy => {
                let cur = self.s.output.clone();
                let shown = if cur.trim().is_empty() {
                    self.s.plan_ok().map(|p| p.output.display().to_string()).unwrap_or_default()
                } else {
                    cur
                };
                self.edit = Some(Edit { target: EditTarget::Output, buf: shown });
            }
            Item::OutTrack(d, kind, k) if !busy => self.edit_title(d, kind, k),
            Item::Codec | Item::Muxer | Item::More | Item::AllChecks => self.toggle(it),
            Item::Threshold if !busy => {
                let buf = format!("{:.0}", self.s.settings.threshold_ms);
                self.edit = Some(Edit { target: EditTarget::Threshold, buf });
            }
            _ => {}
        }
    }

    /// Space on an item.
    fn toggle(&mut self, it: Item) {
        if let Item::HideNotice(name) = &it {
            self.s.hide_check(name);
            return;
        }
        if self.s.busy() && !matches!(it, Item::Segments(_) | Item::More | Item::AllChecks | Item::Check(_)) {
            return;
        }
        let mut replan = true;
        match it {
            Item::Track(src, kind, k) => {
                let v = match (src, kind) {
                    (None, Kind::Audio) => self.s.target_audio.get_mut(k),
                    (None, Kind::Subtitle) => self.s.target_subs.get_mut(k),
                    (Some(i), Kind::Audio) => self.s.donors.get_mut(i).and_then(|d| d.audio.get_mut(k)),
                    (Some(i), Kind::Subtitle) => self.s.donors.get_mut(i).and_then(|d| d.subs.get_mut(k)),
                };
                if let Some(v) = v {
                    *v = !*v;
                }
            }
            Item::Drift(i) => {
                let mut seg = match i {
                    Some(i) => self.s.donor_seg(i),
                    None => self.s.settings.analysis.seg,
                };
                seg.drift = match seg.drift {
                    DriftMode::Auto => DriftMode::Off,
                    DriftMode::Off => DriftMode::On,
                    DriftMode::On => DriftMode::Auto,
                };
                self.set_seg(i, Some(seg));
                replan = false;
            }
            Item::AnalysisSettings => {
                self.analysis_open = !self.analysis_open;
                replan = false;
            }
            Item::Fill => self.s.settings.fill = !self.s.settings.fill,
            Item::Strict => self.s.settings.strict_interleave = !self.s.settings.strict_interleave,
            Item::KeepFailed => self.s.settings.keep_failed = !self.s.settings.keep_failed,
            Item::DropChapters => self.s.drop_chapters = !self.s.drop_chapters,
            Item::DropAttachments => self.s.drop_attachments = !self.s.drop_attachments,
            Item::Codec => {
                // Next choice the plan accepts (copy only works when nothing is re-rendered; the
                // batch leaves it out).
                let n = session::CODECS.len();
                let folders = self.s.mode == Mode::Batch;
                let ok = |k: usize| {
                    if folders {
                        session::CODECS[k] != "copy"
                    } else {
                        self.s.codec_choices.get(k).is_none_or(|c| c.possible)
                    }
                };
                let cur = self.s.settings.codec;
                self.s.settings.codec = (1..=n).map(|d| (cur + d) % n).find(|&k| ok(k)).unwrap_or(0);
            }
            Item::Muxer => self.s.settings.muxer = (self.s.settings.muxer + 1) % session::MUXERS.len(),
            Item::OutTrack(d, Kind::Audio, k) => {
                self.s.default_audio = match d {
                    None => DefaultPick::Target(k),
                    Some(i) => DefaultPick::Donor(i, k),
                };
            }
            Item::More => {
                self.more_options = !self.more_options;
                replan = false;
            }
            Item::AllChecks => {
                self.show_checks = !self.show_checks;
                replan = false;
            }
            other => {
                replan = false;
                self.activate_plain(other);
            }
        }
        if replan {
            self.s.replan();
        }
    }

    /// Items whose Space does what Enter does.
    fn activate_plain(&mut self, it: Item) {
        match it {
            Item::Segments(_)
            | Item::Check(_)
            | Item::Act(_)
            | Item::AddFile
            | Item::File(_)
            | Item::AddFolder
            | Item::Folder(_)
            | Item::Pair(_)
            | Item::OutDir => self.activate(it),
            _ => {}
        }
    }

    fn act(&mut self, a: Act) {
        match a {
            Act::Analyze => self.start_analysis(),
            Act::Cancel => self.s.cancel(),
            Act::Back => match self.s.step {
                Step::Output => self.go(Step::Analysis),
                _ => self.go(Step::Sources),
            },
            Act::Next => match self.s.step {
                Step::Sources => self.go(Step::Analysis),
                _ => self.go(Step::Output),
            },
            Act::Mux => self.ask_mux(),
            Act::OpenFolder => {
                if let Some(f) = self.s.result.as_ref().and_then(|r| r.file.clone()) {
                    open_folder(&f);
                    self.toast(format!("opened {}", f.parent().unwrap_or(&f).display()));
                }
            }
            Act::NextFilm => {
                self.s.reset();
                self.levels = Levels::default();
                self.go(Step::Sources);
            }
            Act::ChooseFolder => self.open_picker(Purpose::OutputFolder),
            Act::RunBatch => self.run_batch(),
            Act::CreateLayout => {
                if !self.s.busy() {
                    self.open_picker(Purpose::LayoutParent)
                }
            }
            Act::PairAgain => {
                self.s.pair_folders();
                self.toast("folders read again");
            }
        }
    }

    /// Edit a track's title; `ALL_TRACKS` of donor `i`: the batch dub of donor folder `i`.
    fn edit_title(&mut self, donor: Option<usize>, kind: Kind, track: usize) {
        if let (Some(i), ALL_TRACKS) = (donor, track) {
            let buf = self.s.folders.names(i).title.unwrap_or_default();
            self.edit = Some(Edit { target: EditTarget::Title(donor, kind, track), buf });
            return;
        }
        let names = match donor {
            None => &self.s.target_names,
            Some(i) => &self.s.donors[i].names,
        };
        let cur = names.iter().find(|n| n.0 == kind && n.1 == track).and_then(|n| n.2.title.clone());
        let shown = cur.or_else(|| panel::planned_title(&self.s, donor, kind, track)).unwrap_or_default();
        self.edit = Some(Edit { target: EditTarget::Title(donor, kind, track), buf: shown });
    }

    fn names_mut(&mut self, donor: Option<usize>, kind: Kind, track: usize) -> &mut driftless_core::plan::TrackNames {
        if let (Some(i), ALL_TRACKS) = (donor, track) {
            return self.s.folders.names_mut(i);
        }
        let names = match donor {
            None => &mut self.s.target_names,
            Some(i) => &mut self.s.donors[i].names,
        };
        let pos = match names.iter().position(|n| n.0 == kind && n.1 == track) {
            Some(p) => p,
            None => {
                names.push((kind, track, Default::default()));
                names.len() - 1
            }
        };
        &mut names[pos].2
    }

    fn commit_edit(&mut self, e: Edit) {
        let v = e.buf.trim().to_string();
        match e.target {
            EditTarget::Output => self.s.output = v,
            EditTarget::Nudge(i, seg) => match v.replace(',', ".").trim_end_matches("ms").trim().parse::<f64>() {
                Ok(ms) if ms.abs() <= 5000.0 => {
                    if let Some(d) = self.s.donors.get_mut(i) {
                        let now = d.nudge_of(seg);
                        d.nudge(seg, ms - now);
                    }
                }
                _ => return self.toast("a nudge is a number of ms, -5000 to 5000"),
            },
            EditTarget::Threshold => match v.trim_end_matches("ms").trim().parse::<f64>() {
                Ok(ms) if (5.0..=500.0).contains(&ms) => self.s.settings.threshold_ms = ms,
                _ => return self.toast("the threshold is 5 to 500 ms"),
            },
            EditTarget::Title(d, kind, k) => self.names_mut(d, kind, k).title = Some(v),
        }
        self.s.replan();
    }

    // ---- input -----------------------------------------------------------------------------

    fn event(&mut self, e: TermEvent) {
        match e {
            TermEvent::Key(k) if k.kind != KeyEventKind::Release => self.key(k),
            TermEvent::Mouse(m) => self.mouse(m),
            TermEvent::Paste(s) => self.paste(&s),
            _ => {}
        }
    }

    fn paste(&mut self, s: &str) {
        if let Some(e) = &mut self.edit {
            e.buf.push_str(s.lines().next().unwrap_or("").trim_matches(['"', '\'']));
            return;
        }
        if let Some(Popup::Lang { filter, sel, .. }) = &mut self.popup {
            filter.push_str(s.trim());
            *sel = 0;
            return;
        }
        if self.popup.is_none() {
            // Dropped or pasted files (folders in folders mode).
            match self.s.mode {
                Mode::Single => self.add_paths(parse_paths(s)),
                Mode::Batch => self.add_folders(parse_paths(s)),
            }
        }
    }

    pub fn key(&mut self, k: KeyEvent) {
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        if ctrl && matches!(k.code, KeyCode::Char('q') | KeyCode::Char('c')) {
            return self.request_quit();
        }
        if self.edit.is_some() {
            return self.edit_key(k, ctrl);
        }
        if self.popup.is_some() {
            return self.popup_key(k);
        }
        self.follow = true;
        let item = self.current();
        let shift = k.modifiers.contains(KeyModifiers::SHIFT);
        match k.code {
            KeyCode::F(1) | KeyCode::Char('?') => self.popup = Some(Popup::Help),
            KeyCode::F(2) | KeyCode::F(3) | KeyCode::F(4) if self.s.mode == Mode::Batch => self.set_mode(Mode::Single),
            KeyCode::F(2) => self.go(Step::Sources),
            KeyCode::F(3) => self.go(Step::Analysis),
            KeyCode::F(4) => self.go(Step::Output),
            KeyCode::F(7) => self.set_mode(if self.s.mode == Mode::Single { Mode::Batch } else { Mode::Single }),
            KeyCode::F(5) if self.s.mode == Mode::Batch => self.toast("F6 runs the queue"),
            KeyCode::F(5) => self.start_analysis(),
            KeyCode::F(6) => self.ask_mux(),
            KeyCode::F(8) | KeyCode::Char('L') => self.popup = Some(Popup::Log),
            KeyCode::Esc => {
                if self.s.busy() {
                    self.s.cancel();
                }
            }
            KeyCode::Char('q') => self.request_quit(),
            // Shift-Up/Down or K/J on an output track: move it in the output order.
            KeyCode::Up | KeyCode::Down | KeyCode::Char('K') | KeyCode::Char('J')
                if (shift || matches!(k.code, KeyCode::Char(_))) && matches!(item, Some(Item::OutTrack(..))) =>
            {
                let Some(Item::OutTrack(d, kind, t)) = item else { return };
                let up = matches!(k.code, KeyCode::Up | KeyCode::Char('K'));
                if !self.s.busy() && !self.s.move_track(d, kind, t, if up { -1 } else { 1 }) {
                    self.toast(if up { "already first" } else { "already last" });
                }
            }
            KeyCode::Up | KeyCode::Char('k') | KeyCode::BackTab => self.move_cursor(-1),
            KeyCode::Down | KeyCode::Char('j') | KeyCode::Tab => self.move_cursor(1),
            KeyCode::PageUp => self.move_cursor(-10),
            KeyCode::PageDown => self.move_cursor(10),
            KeyCode::Home => self.move_cursor(-10_000),
            KeyCode::End => self.move_cursor(10_000),
            KeyCode::Enter => {
                if let Some(it) = item {
                    self.activate(it)
                }
            }
            KeyCode::Char(' ') => {
                if let Some(it) = item {
                    self.toggle(it)
                }
            }
            KeyCode::Delete | KeyCode::Backspace => match item {
                Some(Item::Folder(None)) if !self.s.busy() => self.s.remove_batch_targets(),
                Some(Item::Folder(Some(i))) if !self.s.busy() => self.s.remove_batch_donors(i),
                Some(Item::OutDir) if !self.s.busy() => self.s.folders.out_dir = None,
                Some(Item::BatchNames(i)) if !self.s.busy() => *self.s.folders.names_mut(i) = Default::default(),
                Some(Item::File(None)) if !self.s.busy() => {
                    self.s.remove_target();
                    self.levels = Levels::default();
                }
                Some(Item::File(Some(i))) if !self.s.busy() => self.s.remove_donor(i),
                _ => {}
            },
            KeyCode::Char('a') if self.s.mode == Mode::Batch => self.add_folder(),
            KeyCode::Char('a') => {
                if !self.s.busy() {
                    self.open_picker(if self.s.target.is_none() { Purpose::Target } else { Purpose::Donor })
                }
            }
            KeyCode::Char('m') => match item {
                Some(Item::Track(src, Kind::Audio, k)) if !self.s.busy() => match src {
                    None => {
                        let pinned = self.s.target_ref == Some(k);
                        self.s.set_target_ref(if pinned { None } else { Some(k) });
                        self.levels = Levels::default();
                    }
                    Some(i) => {
                        let pinned = self.s.donors[i].ref_track == Some(k);
                        self.s.set_donor_ref(i, if pinned { None } else { Some(k) });
                    }
                },
                _ => self.toast("m works on an audio track row: it picks the track the analysis uses"),
            },
            KeyCode::Char('l') => match item {
                Some(Item::OutTrack(d, kind, k)) if !self.s.busy() => {
                    self.popup = Some(Popup::Lang { donor: d, kind, track: k, filter: String::new(), sel: 0 })
                }
                Some(Item::BatchNames(i)) if !self.s.busy() => {
                    let track = ALL_TRACKS;
                    self.popup =
                        Some(Popup::Lang { donor: Some(i), kind: Kind::Audio, track, filter: String::new(), sel: 0 })
                }
                _ => self.toast("l works on a track row of the output"),
            },
            KeyCode::Char('t') => match item {
                Some(Item::OutTrack(d, kind, k)) if !self.s.busy() => self.edit_title(d, kind, k),
                Some(Item::BatchNames(i)) if !self.s.busy() => self.edit_title(Some(i), Kind::Audio, ALL_TRACKS),
                _ => self.toast("t works on a track row of the output"),
            },
            KeyCode::Char('o') if self.s.step == Step::Output => self.toggle(Item::More),
            KeyCode::Char('c') if self.s.step == Step::Output && self.s.result.is_some() => {
                self.toggle(Item::AllChecks)
            }
            // Playhead.
            KeyCode::Left => self.set_playhead(self.playhead - if shift { 1.0 } else { 5.0 }),
            KeyCode::Right => self.set_playhead(self.playhead + if shift { 1.0 } else { 5.0 }),
            KeyCode::Char(',') => self.set_playhead(self.playhead - 1.0),
            KeyCode::Char('.') => self.set_playhead(self.playhead + 1.0),
            KeyCode::Char('[') => {
                let t = self.checks_times().into_iter().rev().find(|&t| t < self.playhead - 1.0);
                match t {
                    Some(t) => self.set_playhead(t),
                    None => self.toast("no earlier spot to check"),
                }
            }
            KeyCode::Char(']') => {
                let t = self.checks_times().into_iter().find(|&t| t > self.playhead + 1.0);
                match t {
                    Some(t) => self.set_playhead(t),
                    None => self.toast("no later spot to check"),
                }
            }
            KeyCode::Char('z') => self.zoom(0.5, self.playhead),
            KeyCode::Char('x') => self.zoom(2.0, self.playhead),
            KeyCode::Char('w') => self.view = (0.0, self.s.duration()),
            // Nudge what the strip shows: its donor, whole or the segment at the playhead.
            KeyCode::Char('-') | KeyCode::Char('+') | KeyCode::Char('=') | KeyCode::Char('0') => {
                let ms = match k.code {
                    KeyCode::Char('-') => Some(-10.0),
                    KeyCode::Char('0') => None,
                    _ => Some(10.0),
                };
                match item {
                    Some(it @ (Item::Sensitivity(_) | Item::Advanced(_))) if !self.s.busy() => {
                        self.adjust_analysis(it, ms.map(|m: f64| m.signum()));
                    }
                    Some(Item::Threshold) if !self.s.busy() => {
                        let t = &mut self.s.settings.threshold_ms;
                        *t = match ms {
                            Some(d) => (*t + d / 2.0).clamp(5.0, 500.0),
                            None => 40.0,
                        };
                    }
                    _ => self.nudge(self.nudge_focus(), ms),
                }
            }
            KeyCode::Char('s') => {
                self.nudge_segment = !self.nudge_segment;
                self.toast(if self.nudge_segment {
                    "the nudge works on the segment at the playhead"
                } else {
                    "the nudge works on the whole dub"
                });
            }
            KeyCode::Char('d') => {
                let ds = self.analyzed_donors();
                if let Some(k) = ds.iter().position(|&i| i == self.s.focus_donor) {
                    self.s.focus_donor = ds[(k + 1) % ds.len()];
                } else if let Some(&i) = ds.first() {
                    self.s.focus_donor = i;
                }
            }
            _ => {}
        }
    }

    /// Set segment settings: donor `i`'s own (`None` value: follow the defaults) or the defaults.
    fn set_seg(&mut self, i: Option<usize>, seg: Option<SegmentOptions>) {
        match i {
            Some(i) => self.s.set_donor_seg(i, seg),
            None => {
                let mut a = self.s.settings.analysis;
                a.seg = seg.unwrap_or_default();
                self.s.set_analysis_settings(a);
            }
        }
    }

    /// `- +` (`dir` -1 / +1) or `0` (`None`, reset) on a sensitivity or advanced row.
    fn adjust_analysis(&mut self, it: Item, dir: Option<f64>) {
        match it {
            Item::Sensitivity(i) => {
                let seg = dir.map(|d| {
                    let mut seg = i.map_or(self.s.settings.analysis.seg, |i| self.s.donor_seg(i));
                    seg.sensitivity = ((seg.sensitivity + 0.05 * d) * 20.0).round().clamp(0.0, 20.0) / 20.0;
                    seg
                });
                match (i, seg) {
                    // 0 on a donor: back to the defaults; on the defaults: the default sensitivity.
                    (Some(i), s) => self.set_seg(Some(i), s),
                    (None, Some(s)) => self.set_seg(None, Some(s)),
                    (None, None) => {
                        let mut s = self.s.settings.analysis.seg;
                        s.sensitivity = SegmentOptions::default().sensitivity;
                        self.set_seg(None, Some(s));
                    }
                }
            }
            Item::Advanced(k) => {
                let mut a = self.s.settings.analysis;
                let def = session::AnalysisSettings::default();
                match (k, dir) {
                    (Adv::MinProbes, Some(d)) => {
                        a.seg.min_probes = (a.seg.min_probes as f64 + d).clamp(1.0, 50.0) as usize
                    }
                    (Adv::MinProbes, None) => a.seg.min_probes = def.seg.min_probes,
                    (Adv::MinLength, Some(d)) => a.seg.min_length = (a.seg.min_length + 10.0 * d).clamp(0.0, 1800.0),
                    (Adv::MinLength, None) => a.seg.min_length = def.seg.min_length,
                    (Adv::MinConfidence, Some(d)) => {
                        a.min_confidence = ((a.min_confidence + 0.05 * d) * 20.0).round().clamp(1.0, 18.0) / 20.0
                    }
                    (Adv::MinConfidence, None) => a.min_confidence = def.min_confidence,
                    (Adv::ProbeStep, Some(d)) => a.probe_step = (a.probe_step + d).clamp(2.0, 60.0),
                    (Adv::ProbeStep, None) => a.probe_step = def.probe_step,
                    (Adv::ProbeWindow, Some(d)) => a.probe_window = (a.probe_window + d).clamp(4.0, 60.0),
                    (Adv::ProbeWindow, None) => a.probe_window = def.probe_window,
                }
                let new_analysis =
                    a.probes_differ(&self.s.settings.analysis) && self.s.donors.iter().any(|d| d.analysis.is_some());
                self.s.set_analysis_settings(a);
                if new_analysis {
                    self.toast("the measurements changed: analyze again (F5)");
                }
            }
            _ => {}
        }
    }

    fn edit_key(&mut self, k: KeyEvent, ctrl: bool) {
        let Some(e) = &mut self.edit else { return };
        match k.code {
            KeyCode::Esc => self.edit = None,
            KeyCode::Enter | KeyCode::Tab => {
                let e = self.edit.take().unwrap();
                self.commit_edit(e);
            }
            KeyCode::Backspace => {
                e.buf.pop();
            }
            KeyCode::Char('u') if ctrl => e.buf.clear(),
            KeyCode::Char('w') if ctrl => {
                let trimmed = e.buf.trim_end().len();
                e.buf.truncate(trimmed);
                let cut = e.buf.rfind([' ', '/', '\\']).map(|p| p + 1).unwrap_or(0);
                e.buf.truncate(cut);
            }
            KeyCode::Char(c) if !ctrl => e.buf.push(c),
            _ => {}
        }
    }

    /// Languages matching `filter`; with `auto`, an "Automatic" entry (an empty code) first.
    pub fn lang_matches(filter: &str, auto: bool) -> Vec<(&'static str, String)> {
        let f = filter.trim().to_lowercase();
        let mut all: Vec<&lang::Lang> = lang::LANGS
            .iter()
            .filter(|l| {
                f.is_empty()
                    || l.name.to_lowercase().starts_with(&f)
                    || l.bib.starts_with(&f)
                    || l.term.starts_with(&f)
                    || l.alpha2 == f
                    || l.aliases.iter().any(|a| a.starts_with(&f))
            })
            .collect();
        all.sort_by_key(|l| l.name);
        let mut v: Vec<(&'static str, String)> = Vec::new();
        if auto && f.is_empty() {
            v.push(("", "Automatic (the track's language)".into()));
        }
        if f.is_empty() || "undetermined".starts_with(&f) || f == "und" {
            v.push(("und", "Undetermined".into()));
        }
        v.extend(all.into_iter().map(|l| (l.bib, format!("{}  ({})", l.name, l.bib))));
        v
    }

    fn popup_key(&mut self, k: KeyEvent) {
        let Some(popup) = self.popup.take() else { return };
        match popup {
            Popup::Help | Popup::Log => {
                if !matches!(k.code, KeyCode::Esc | KeyCode::Enter | KeyCode::Char('q') | KeyCode::F(1) | KeyCode::F(8))
                    && !matches!(k.code, KeyCode::Char('?') | KeyCode::Char('L'))
                {
                    self.popup = Some(popup);
                }
            }
            Popup::Confirm => match k.code {
                KeyCode::Char('y') | KeyCode::Char('Y') | KeyCode::Enter => self.s.start_mux(true),
                _ => self.toast("nothing written"),
            },
            Popup::Pair { row, mut sel } => {
                let n = self.pair_choices(row).len();
                match k.code {
                    KeyCode::Esc => return,
                    KeyCode::Enter => return self.choose_pair(row, sel),
                    KeyCode::Down | KeyCode::Char('j') => sel = (sel + 1).min(n.saturating_sub(1)),
                    KeyCode::Up | KeyCode::Char('k') => sel = sel.saturating_sub(1),
                    _ => {}
                }
                self.popup = Some(Popup::Pair { row, sel });
            }
            Popup::Lang { donor, kind, track, mut filter, mut sel } => {
                let n = Self::lang_matches(&filter, track == ALL_TRACKS).len();
                match k.code {
                    KeyCode::Esc => return,
                    KeyCode::Enter => {
                        if let Some((code, _)) = Self::lang_matches(&filter, track == ALL_TRACKS).get(sel) {
                            self.names_mut(donor, kind, track).language = Some(code.to_string());
                            self.s.replan();
                        }
                        return;
                    }
                    KeyCode::Down => sel = (sel + 1).min(n.saturating_sub(1)),
                    KeyCode::Up => sel = sel.saturating_sub(1),
                    KeyCode::PageDown => sel = (sel + 10).min(n.saturating_sub(1)),
                    KeyCode::PageUp => sel = sel.saturating_sub(10),
                    KeyCode::Backspace => {
                        filter.pop();
                        sel = 0;
                    }
                    KeyCode::Char(c) => {
                        filter.push(c);
                        sel = 0;
                    }
                    _ => {}
                }
                self.popup = Some(Popup::Lang { donor, kind, track, filter, sel });
            }
            Popup::Picker(mut p) => match p.key(k) {
                picker::Outcome::Open => self.popup = Some(Popup::Picker(p)),
                picker::Outcome::Cancel => {}
                picker::Outcome::Chosen(path) => self.picked(p.purpose, path),
            },
        }
    }

    fn picked(&mut self, purpose: Purpose, path: PathBuf) {
        match purpose {
            Purpose::Target => {
                self.s.set_target(path);
                self.levels = Levels::default();
                self.go(Step::Sources);
            }
            Purpose::Donor => self.add_paths(vec![path]),
            Purpose::TargetFolder => self.s.set_batch_targets(path),
            Purpose::DonorFolder => self.s.add_batch_donors(path),
            Purpose::BatchOutFolder => self.s.folders.out_dir = Some(path),
            Purpose::LayoutParent => match self.s.create_batch_layout(&path) {
                Ok(()) => self.toast(format!("created Targets, Donors and Output in {}", path.display())),
                Err(e) => self.toast(e),
            },
            Purpose::OutputFolder => {
                // A folder was chosen: keep the planned file name.
                let file = self
                    .s
                    .plan_ok()
                    .and_then(|p| p.output.file_name().map(|n| n.to_os_string()))
                    .unwrap_or_else(|| "output.mkv".into());
                self.s.output = path.join(file).display().to_string();
                self.s.replan();
            }
        }
    }

    fn hit_at(&self, col: u16, row: u16) -> Option<Hit> {
        // Later hits are drawn on top (popups last).
        self.hits.iter().rev().find(|(r, _)| contains(*r, col, row)).map(|(_, h)| h.clone())
    }

    fn mouse(&mut self, m: MouseEvent) {
        let (col, row) = (m.column, m.row);
        match m.kind {
            MouseEventKind::Down(MouseButton::Left) => {
                if self.edit.is_some() {
                    let e = self.edit.take().unwrap();
                    self.commit_edit(e);
                }
                match self.hit_at(col, row) {
                    Some(Hit::Key(code)) => self.key(KeyEvent::new(code, KeyModifiers::NONE)),
                    Some(Hit::Row(k, key)) if self.popup.is_none() => {
                        self.cursor = k;
                        self.cursor_item = self.nav().get(k).map(|x| x.1.clone());
                        self.strip_follows_cursor();
                        match key {
                            Some(code) => self.key(KeyEvent::new(code, KeyModifiers::NONE)),
                            None => {
                                if let Some(it) = self.current() {
                                    // A click ticks, toggles or presses: what Space does.
                                    self.toggle(it);
                                }
                            }
                        }
                    }
                    Some(Hit::Timeline) if self.popup.is_none() => {
                        self.drag = Some(Drag { col, view: self.view, moved: false });
                    }
                    Some(Hit::FocusDonor(i)) => self.s.focus_donor = i,
                    Some(Hit::Popup(n)) => self.popup_click(n),
                    _ => {
                        // A click outside a popup closes it (except while confirming).
                        if matches!(
                            self.popup,
                            Some(Popup::Help | Popup::Log | Popup::Lang { .. } | Popup::Pair { .. })
                        ) {
                            self.popup = None;
                        }
                    }
                }
            }
            MouseEventKind::Drag(MouseButton::Left) => {
                if let Some(d) = &mut self.drag {
                    let w = self.plot.width.max(1) as f64;
                    let span = d.view.1 - d.view.0;
                    let dx = col as f64 - d.col as f64;
                    if dx.abs() >= 1.0 {
                        d.moved = true;
                    }
                    let dur = self.s.duration();
                    let a = (d.view.0 - dx / w * span).clamp(0.0, (dur - span).max(0.0));
                    self.view = (a, a + span);
                }
            }
            MouseEventKind::Up(MouseButton::Left) => {
                if let Some(d) = self.drag.take() {
                    if !d.moved {
                        let t = self.time_at(col);
                        self.set_playhead(t);
                    }
                }
            }
            MouseEventKind::ScrollUp | MouseEventKind::ScrollDown => {
                let up = m.kind == MouseEventKind::ScrollUp;
                if let Some(Popup::Lang { sel, filter, track, .. }) = &mut self.popup {
                    let n = Self::lang_matches(filter, *track == ALL_TRACKS).len();
                    *sel = if up { sel.saturating_sub(3) } else { (*sel + 3).min(n.saturating_sub(1)) };
                } else if let Some(Popup::Picker(p)) = &mut self.popup {
                    p.scroll(if up { -3 } else { 3 });
                } else if self.popup.is_some() {
                } else if self.s.mode == Mode::Single && contains(self.plot, col, row)
                    || matches!(self.hit_at(col, row), Some(Hit::Timeline))
                {
                    let t = self.time_at(col);
                    self.zoom(if up { 0.8 } else { 1.25 }, t);
                } else if col < self.plot.x.saturating_sub(17) || self.s.mode == Mode::Batch {
                    // The panel scrolls.
                    self.follow = false;
                    self.scroll = if up { self.scroll.saturating_sub(3) } else { self.scroll + 3 };
                }
            }
            _ => {}
        }
    }

    fn popup_click(&mut self, n: usize) {
        if n == usize::MAX - 1 {
            // Inside the popup, on nothing in particular.
            return;
        }
        if n == usize::MAX {
            // Outside: closes it, except a confirmation (it needs an answer).
            if !matches!(self.popup, Some(Popup::Confirm)) {
                self.popup = None;
            }
            return;
        }
        match self.popup.take() {
            Some(Popup::Pair { row, .. }) => self.choose_pair(row, n),
            Some(Popup::Lang { donor, kind, track, filter, .. }) => {
                if let Some((code, _)) = Self::lang_matches(&filter, track == ALL_TRACKS).get(n) {
                    self.names_mut(donor, kind, track).language = Some(code.to_string());
                    self.s.replan();
                }
            }
            Some(Popup::Picker(mut p)) => match p.click(n) {
                picker::Outcome::Open => self.popup = Some(Popup::Picker(p)),
                picker::Outcome::Cancel => {}
                picker::Outcome::Chosen(path) => self.picked(p.purpose, path),
            },
            Some(Popup::Confirm) => {
                if n == 0 {
                    self.s.start_mux(true)
                } else {
                    self.toast("nothing written")
                }
            }
            other => self.popup = other,
        }
    }

    pub fn time_at(&self, col: u16) -> f64 {
        let w = self.plot.width.max(1) as f64;
        let x = (col.saturating_sub(self.plot.x)) as f64 + 0.5;
        (self.view.0 + x / w * (self.view.1 - self.view.0)).clamp(0.0, self.s.duration())
    }
}

fn contains(r: Rect, col: u16, row: u16) -> bool {
    col >= r.x && col < r.x + r.width && row >= r.y && row < r.y + r.height
}

/// Paths from pasted or dropped text: one per line, or several quoted on one line.
fn parse_paths(s: &str) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for line in s.lines().map(str::trim).filter(|l| !l.is_empty()) {
        if PathBuf::from(line.trim_matches(['"', '\''])).exists() {
            out.push(PathBuf::from(line.trim_matches(['"', '\''])));
            continue;
        }
        // Several quoted paths, or space-separated with backslash escapes (Linux terminals).
        let mut cur = String::new();
        let mut quote: Option<char> = None;
        let mut chars = line.chars().peekable();
        while let Some(c) = chars.next() {
            match (c, quote) {
                ('"' | '\'', None) => quote = Some(c),
                (q, Some(open)) if q == open => quote = None,
                ('\\', None) if chars.peek() == Some(&' ') => cur.push(chars.next().unwrap()),
                (' ', None) => {
                    if !cur.is_empty() {
                        out.push(PathBuf::from(std::mem::take(&mut cur)));
                    }
                }
                _ => cur.push(c),
            }
        }
        if !cur.is_empty() {
            out.push(PathBuf::from(cur));
        }
    }
    out
}

fn open_folder(file: &std::path::Path) {
    driftless_core::tools::reveal(file);
}

#[cfg(test)]
mod tests;
