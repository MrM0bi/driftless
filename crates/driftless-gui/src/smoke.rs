//! Unattended smoke test of the real GUI (used from WSL against the Windows build, see
//! docs/testing.md). With `DRIFTLESS_GUI_SMOKE=<dir>` set, the app saves the sources step
//! (`<dir>/sources.bmp`) once the files given on the command line (target, then donors) are probed,
//! analyzes them and saves `<dir>/analyzed.bmp`.
//! With `DRIFTLESS_GUI_SMOKE_PLAY=1` it then plays the first spot to check for a few seconds and
//! saves `<dir>/playing.bmp` (with `DRIFTLESS_GUI_SMOKE_NUDGE=<ms>` after nudging the segment at the
//! playhead; `_COMPARE`, `_AB`, `_LOOP` turn on the split picture, A/B and the loop). With `DRIFTLESS_GUI_SMOKE_OUT=<file.mkv>` it shows the output step
//! (`<dir>/output.bmp`), muxes and verifies into that file (overwriting it) and saves
//! `<dir>/muxed.bmp`. With `DRIFTLESS_GUI_SMOKE_BATCH=1` the GUI starts in batch mode and the
//! command line holds folders instead (target folder, then donor folders; `DRIFTLESS_GUI_SMOKE_OUT`
//! is the output folder): it saves the queue (`batch-queue.bmp`; without folders only that, the
//! first-run layout), runs it, saves it while running (`batch-running.bmp`), when done
//! (`batch.bmp`) and with the drift graphs open (`batch-drift.bmp`). `<dir>/log.txt` gets the log;
//! then the window closes.

use crate::app::{App, Mode, Phase, Step};
use eframe::egui;
use std::path::PathBuf;
use std::time::Instant;

#[derive(Default)]
pub struct Smoke {
    dir: Option<PathBuf>,
    play: bool,
    /// Segment nudge (ms) applied at the playhead during the play step.
    nudge: Option<f64>,
    out: Option<PathBuf>,
    pub folders: bool,
    shot_running: bool,
    state: State,
}

#[derive(Default, Clone, Copy, PartialEq)]
enum Shot {
    Sources,
    #[default]
    Analyzed,
    Output,
    Playing,
    Muxed,
    Folders,
    BatchRunning,
    BatchDrift,
    Batch,
}

#[derive(Default, Clone, Copy, PartialEq)]
enum State {
    #[default]
    WaitProbe,
    Analyzing,
    /// A few frames to lay out the result, then the screenshot.
    Settle(Shot, u32),
    WaitShot(Shot),
    Playing(Instant),
    Muxing,
    Batch,
    Done,
}

impl Smoke {
    pub fn from_env() -> Self {
        Smoke {
            dir: std::env::var_os("DRIFTLESS_GUI_SMOKE").map(PathBuf::from),
            play: std::env::var_os("DRIFTLESS_GUI_SMOKE_PLAY").is_some(),
            nudge: std::env::var("DRIFTLESS_GUI_SMOKE_NUDGE").ok().and_then(|v| v.parse().ok()),
            out: std::env::var_os("DRIFTLESS_GUI_SMOKE_OUT").map(PathBuf::from),
            folders: std::env::var_os("DRIFTLESS_GUI_SMOKE_BATCH").is_some(),
            shot_running: false,
            state: State::default(),
        }
    }

    pub fn step(app: &mut App, ctx: &egui::Context) {
        let Some(dir) = app.smoke.dir.clone() else { return };
        ctx.request_repaint_after(std::time::Duration::from_millis(100));
        let probed =
            app.target.as_ref().is_some_and(|t| t.info.is_some()) && app.donors.iter().all(|d| d.src.info.is_some());
        let state = app.smoke.state;
        let running_far = app.folders.running().is_some() && app.fraction > 0.5;
        app.smoke.state = match state {
            State::WaitProbe if app.smoke.folders => State::Settle(Shot::Folders, 0),
            State::Batch if app.phase == Phase::Idle => State::Settle(Shot::Batch, 0),
            State::Batch if running_far && !app.smoke.shot_running => {
                app.smoke.shot_running = true;
                State::Settle(Shot::BatchRunning, 0)
            }
            State::WaitProbe if probed && app.lanes.thumbs.iter().filter(|t| t.1.is_some()).count() > 20 => {
                State::Settle(Shot::Sources, 0)
            }
            State::Analyzing if app.phase == Phase::Idle => State::Settle(Shot::Analyzed, 0),
            State::Playing(since) if since.elapsed().as_secs_f64() > 5.0 => {
                if let Some(ms) = app.smoke.nudge.take() {
                    app.nudge_segment = true;
                    if let Some((i, Some(k))) = app.nudge_focus() {
                        let d = &mut app.donors[i];
                        if d.segment_nudges_ms.len() <= k {
                            d.segment_nudges_ms.resize(k + 1, 0.0);
                        }
                        d.segment_nudges_ms[k] = ms;
                        app.replan();
                    }
                }
                State::Settle(Shot::Playing, 0)
            }
            State::Muxing if app.phase == Phase::Idle => State::Settle(Shot::Muxed, 0),
            State::Settle(s, n) if n < 12 => State::Settle(s, n + 1),
            State::Settle(s, _) => {
                ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::UserData::default()));
                State::WaitShot(s)
            }
            State::WaitShot(s) => {
                let shot = ctx.input(|i| {
                    i.raw.events.iter().find_map(|e| match e {
                        egui::Event::Screenshot { image, .. } => Some(image.clone()),
                        _ => None,
                    })
                });
                let Some(img) = shot else { return };
                let _ = std::fs::create_dir_all(&dir);
                let name = match s {
                    Shot::Sources => "sources.bmp",
                    Shot::Analyzed => "analyzed.bmp",
                    Shot::Output => "output.bmp",
                    Shot::Playing => "playing.bmp",
                    Shot::Muxed => "muxed.bmp",
                    Shot::Folders => "batch-queue.bmp",
                    Shot::BatchDrift => "batch-drift.bmp",
                    Shot::BatchRunning => "batch-running.bmp",
                    Shot::Batch => "batch.bmp",
                };
                let _ = std::fs::write(dir.join(name), bmp(&img));
                let mut log: Vec<String> = app.log.iter().map(|(_, l)| l.clone()).collect();
                if let Some(p) = &app.player {
                    log.push(format!(
                        "player: position {:.2}, frame {:?}, error {:?}",
                        p.position, p.frame_time, p.error
                    ));
                }
                let _ = std::fs::write(dir.join("log.txt"), log.join("\n"));
                Self::next(app, s)
            }
            s => s,
        };
    }

    fn next(app: &mut App, after: Shot) -> State {
        match after {
            Shot::Folders if app.folders.targets.is_none() => {}
            Shot::Batch => {
                for r in &app.folders.rows {
                    app.ctx.data_mut(|d| d.insert_temp(egui::Id::new(("drift-open", &r.target)), true));
                }
                return State::Settle(Shot::BatchDrift, 0);
            }
            Shot::Folders => {
                app.folders.out_dir = app.smoke.out.clone();
                app.start_batch();
                return State::Batch;
            }
            Shot::BatchRunning if app.folders.rows.iter().any(|r| r.state.running()) => {
                return State::Batch;
            }
            Shot::BatchRunning => return State::Settle(Shot::Batch, 0),
            _ => {}
        }
        if app.mode == Mode::Batch {
            app.ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return State::Done;
        }
        if after == Shot::Sources {
            if app.can_analyze() {
                app.start_analysis();
                return State::Analyzing;
            }
            return State::Settle(Shot::Analyzed, 0);
        }
        if after == Shot::Output {
            app.start_mux(true);
            return State::Muxing;
        }
        if after == Shot::Analyzed && app.smoke.play {
            let t = app.checks().iter().find_map(|c| c.time).unwrap_or(app.duration() / 2.0);
            let env = |k: &str| std::env::var_os(k).is_some();
            if let Some(p) = &mut app.player {
                if env("DRIFTLESS_GUI_SMOKE_COMPARE") {
                    p.set_compare_mode(crate::player::CompareMode::Vertical);
                }
                if env("DRIFTLESS_GUI_SMOKE_AB") {
                    let mut l = p.listen;
                    l.alternate = true;
                    p.set_listen(l);
                }
                p.seek((t - 2.0).max(0.0));
                p.set_looping(env("DRIFTLESS_GUI_SMOKE_LOOP"));
                p.play();
            }
            return State::Playing(Instant::now());
        }
        if after != Shot::Muxed {
            if let Some(p) = &mut app.player {
                p.pause();
            }
            if let Some(out) = app.smoke.out.clone() {
                if app.plan_ok().is_some() {
                    app.output = out.display().to_string();
                    app.replan();
                    app.step = Step::Output;
                    return State::Settle(Shot::Output, 0);
                }
            }
        }
        app.ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        State::Done
    }
}

/// 24-bit bottom-up BMP (no image codec dependency for a test hook).
fn bmp(img: &egui::ColorImage) -> Vec<u8> {
    let [w, h] = img.size;
    let row = (w * 3).div_ceil(4) * 4;
    let size = 54 + row * h;
    let mut b = Vec::with_capacity(size);
    b.extend_from_slice(b"BM");
    b.extend_from_slice(&(size as u32).to_le_bytes());
    b.extend_from_slice(&[0; 4]);
    b.extend_from_slice(&54u32.to_le_bytes());
    b.extend_from_slice(&40u32.to_le_bytes());
    b.extend_from_slice(&(w as i32).to_le_bytes());
    b.extend_from_slice(&(h as i32).to_le_bytes());
    b.extend_from_slice(&1u16.to_le_bytes());
    b.extend_from_slice(&24u16.to_le_bytes());
    b.extend_from_slice(&[0; 24]);
    for y in (0..h).rev() {
        for x in 0..w {
            let c = img.pixels[y * w + x];
            b.extend_from_slice(&[c.b(), c.g(), c.r()]);
        }
        b.resize(b.len() + row - w * 3, 0);
    }
    b
}
