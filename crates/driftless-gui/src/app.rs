//! GUI state on top of the shared session (`driftless_core::session`: files, ticks, analysis, plan,
//! mux, worker threads): the player, the timeline's lanes and view, and what only the GUI shows.

use crate::lanes::Lanes;
use crate::player::{self, Listen, Player};
use driftless_core::Tools;
use driftless_core::probe::MediaInfo;
pub use driftless_core::session::{DefaultPick, LogKind, MUXERS, Mode, Phase, Session, Settings, Step, Update};
use eframe::egui;
use std::path::PathBuf;
use std::sync::Arc;

pub struct App {
    pub s: Session,
    pub ctx: egui::Context,
    pub show_log: bool,
    pub show_checks: bool,
    pub more_options: bool,
    /// The player's nudge applies to the segment at the playhead (else to the whole dub).
    pub nudge_segment: bool,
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
    pub confirm_overwrite: bool,
    pub smoke: crate::smoke::Smoke,
    close_when_idle: bool,
}

impl std::ops::Deref for App {
    type Target = Session;
    fn deref(&self) -> &Session {
        &self.s
    }
}

impl std::ops::DerefMut for App {
    fn deref_mut(&mut self) -> &mut Session {
        &mut self.s
    }
}

const STORAGE_KEY: &str = "driftless-settings";

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>, files: Vec<PathBuf>) -> Self {
        crate::theme::apply(&cc.egui_ctx);
        let settings: Settings = cc.storage.and_then(|s| eframe::get_value(s, STORAGE_KEY)).unwrap_or_default();
        let app = Self::with(cc.egui_ctx.clone(), settings, files);
        app.s.run_checks(crate::system::checks);
        app
    }

    pub fn with(ctx: egui::Context, settings: Settings, files: Vec<PathBuf>) -> Self {
        let tools = Tools::locate().map_err(|e| format!("{e:#}"));
        let player = tools.as_ref().ok().map(|t| Player::new(t.clone()));
        let wake_ctx = ctx.clone();
        let mut app = App {
            s: Session::new(tools, settings, Arc::new(move || wake_ctx.request_repaint())),
            ctx,
            show_log: false,
            show_checks: false,
            more_options: false,
            nudge_segment: false,
            drift_y: None,
            tracks_extra: 0.0,
            compare_pick: None,
            player,
            lanes: Lanes::empty(),
            view: (0.0, 0.0),
            confirm_overwrite: false,
            smoke: crate::smoke::Smoke::from_env(),
            close_when_idle: false,
        };
        if app.smoke.folders {
            app.s.mode = Mode::Batch;
            app.add_folders(files);
        } else {
            app.add_files(files);
        }
        app
    }

    // ---- sources (GUI side effects on top of the session) ----------------------------------

    pub fn add_files(&mut self, files: Vec<PathBuf>) {
        for f in files {
            if self.s.target.is_none() {
                self.set_target(f);
            } else {
                self.add_donor(f);
            }
        }
    }

    /// Dropped in folders mode: the first folder becomes the target folder when none is set, the
    /// rest donor folders (a dropped file stands for its folder).
    pub fn add_folders(&mut self, paths: Vec<PathBuf>) {
        for p in paths {
            let dir = if p.is_dir() { p } else { p.parent().map(PathBuf::from).unwrap_or(p) };
            if self.s.folders.targets.is_none() {
                self.s.set_batch_targets(dir);
            } else {
                self.s.add_batch_donors(dir);
            }
        }
    }

    pub fn set_target(&mut self, p: PathBuf) {
        self.s.set_target(p);
        self.drift_y = None;
        self.lanes = Lanes::empty();
    }

    pub fn add_donor(&mut self, p: PathBuf) {
        self.s.add_donor(p);
    }

    pub fn remove_target(&mut self) {
        self.s.remove_target();
        self.lanes = Lanes::empty();
        if let Some(p) = &mut self.player {
            p.set_spec(None);
        }
    }

    pub fn remove_donor(&mut self, i: usize) {
        self.s.remove_donor(i);
        self.sync_player();
    }

    pub fn set_target_ref(&mut self, t: Option<usize>) {
        self.s.set_target_ref(t);
        self.sync_player();
    }

    pub fn set_donor_ref(&mut self, i: usize, t: Option<usize>) {
        self.s.set_donor_ref(i, t);
        self.sync_player();
    }

    // ---- player ----------------------------------------------------------------------------

    /// Picture sources for the compare mode: 0 = the target, `i + 1` = donor `i` (donors in the plan
    /// with video).
    pub fn compare_sources(&self) -> Vec<(usize, String)> {
        let mut v = vec![(0, "Target".to_string())];
        for &i in &self.s.plan_donors {
            if self.s.donors[i].src.ok().is_some_and(|m| m.video.is_some()) {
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
            let dp = self.s.donor_plan(i)?.clone();
            Some((self.s.donors[i].src.ok()?.clone(), dp))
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
        let d = self.s.donors.get(i)?;
        let seg = if self.nudge_segment { d.segment_at(pl.position) } else { None };
        Some((i, seg))
    }

    /// Rebuild the plan (cheap; after every edit) and point the player at it.
    pub fn replan(&mut self) {
        self.s.replan();
        self.sync_player();
    }

    /// Point the player at the target and the planned dubs.
    pub fn sync_player(&mut self) {
        let Some(t) = self.s.target_info().cloned() else { return };
        let mut dubs = Vec::new();
        let mut ref_track = driftless_core::analyze::pick_target_track(&t, None).unwrap_or(0);
        let kept: Vec<usize> = match self.s.plan_ok() {
            Some(p) => p.target_audio.clone(),
            None => (0..t.audio.len()).filter(|&k| self.s.target_audio.get(k).copied().unwrap_or(true)).collect(),
        };
        if let Some(plan) = self.s.plan_ok() {
            if let Some(first) = plan.donors.first() {
                ref_track = first.target_ref_track;
            }
            for (k, dp) in plan.donors.iter().enumerate() {
                let i = self.s.plan_donors[k];
                let Some(info) = self.s.donors[i].src.ok() else { continue };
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

    /// Mux button: confirm first if the output exists.
    pub fn ask_mux(&mut self) {
        if self.s.plan_ok().is_none() {
            return;
        }
        if self.s.output_exists() {
            self.confirm_overwrite = true;
        } else {
            self.start_mux(false);
        }
    }

    pub fn start_mux(&mut self, force: bool) {
        self.confirm_overwrite = false;
        if !self.s.can_mux() {
            return;
        }
        if let Some(p) = &mut self.player {
            p.pause();
        }
        self.s.start_mux(force);
    }

    /// Start over with a new film (keeps settings).
    pub fn reset(&mut self) {
        self.remove_target();
        self.s.reset();
    }

    // ---- jobs ------------------------------------------------------------------------------

    /// Window close while a job runs: cancel it (the pipeline removes partial files) and close after.
    /// Returns true if the close should go ahead now.
    pub fn close_requested(&mut self) -> bool {
        if !self.s.busy() {
            return true;
        }
        self.close_when_idle = true;
        self.s.cancel();
        false
    }

    /// Drain worker messages and react. Returns true when a deferred close is due.
    pub fn pump(&mut self) -> bool {
        for u in self.s.pump() {
            match u {
                Update::TargetProbed => {
                    if let (Ok(tools), Some(t)) = (self.s.tools.clone(), self.s.target_info().cloned()) {
                        self.lanes = Lanes::for_target(&tools, &t);
                        self.view = (0.0, t.duration);
                    }
                    self.sync_player();
                }
                Update::DonorProbed(_) => {}
                Update::AnalysisDone => {
                    self.sync_player();
                    if let (Ok(tools), Some(t)) = (self.s.tools.clone(), self.s.target_info().cloned()) {
                        let track =
                            self.s.plan_ok().and_then(|p| p.donors.first()).map(|d| d.target_ref_track).unwrap_or(0);
                        self.lanes.load_level(&tools, &t, track);
                        let jobs: Vec<(usize, MediaInfo, usize)> = self
                            .s
                            .active_donors()
                            .into_iter()
                            .filter_map(|i| {
                                let d = &self.s.donors[i];
                                Some((i, d.src.ok()?.clone(), d.analysis.as_ref()?.dub.track))
                            })
                            .collect();
                        self.lanes.load_donor_levels(&tools, jobs);
                    }
                }
                Update::Muxed | Update::BatchDone => {}
                Update::Failed { cancelled } => self.show_log |= !cancelled,
            }
        }
        self.close_when_idle && !self.s.busy()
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
            match self.mode {
                Mode::Single => self.add_files(dropped),
                Mode::Batch => self.add_folders(dropped),
            }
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

    #[test]
    fn gui_side_effects_follow_the_session() {
        let mut a = App::with(egui::Context::default(), Settings::default(), vec![]);
        a.s.tools = Err("no tools in tests".into());
        a.player = None;
        a.add_files(vec!["/m/target.mkv".into(), "/m/de.mp4".into()]);
        a.drift_y = Some((-1.0, 1.0));
        a.set_target("/m/other.mkv".into());
        assert_eq!(a.drift_y, None);
        assert_eq!(a.donors.len(), 1);
    }
}
