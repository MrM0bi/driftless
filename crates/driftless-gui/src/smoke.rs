//! Unattended smoke test of the real GUI (used from WSL against the Windows build, see
//! docs/testing.md). With `DRIFTLESS_GUI_SMOKE=<dir>` set, the app analyzes the files given on the
//! command line as soon as both are probed and saves `<dir>/analyzed.bmp`. With
//! `DRIFTLESS_GUI_SMOKE_OUT=<file.mkv>` it then muxes and verifies into that file (overwriting it)
//! and saves `<dir>/muxed.bmp`. `<dir>/log.txt` gets the log; then the window closes.

use crate::app::{App, Phase};
use eframe::egui;
use std::path::PathBuf;

#[derive(Default)]
pub struct Smoke {
    dir: Option<PathBuf>,
    out: Option<PathBuf>,
    state: State,
}

#[derive(Default, Clone, Copy, PartialEq)]
enum Step {
    #[default]
    Analyze,
    Mux,
}

#[derive(Default, Clone, Copy, PartialEq)]
enum State {
    #[default]
    WaitProbe,
    Running(Step),
    /// Job done; a few frames to lay out the result, then the screenshot.
    Settle(Step, u32),
    WaitShot(Step),
    Done,
}

impl Smoke {
    pub fn from_env() -> Self {
        Smoke {
            dir: std::env::var_os("DRIFTLESS_GUI_SMOKE").map(PathBuf::from),
            out: std::env::var_os("DRIFTLESS_GUI_SMOKE_OUT").map(PathBuf::from),
            state: State::default(),
        }
    }

    pub fn step(app: &mut App, ctx: &egui::Context) {
        let Some(dir) = app.smoke.dir.clone() else { return };
        ctx.request_repaint_after(std::time::Duration::from_millis(100));
        let state = app.smoke.state;
        app.smoke.state = match state {
            State::WaitProbe if app.can_analyze() => {
                app.start_analysis();
                State::Running(Step::Analyze)
            }
            State::WaitProbe if app.target_info.as_ref().is_some_and(|r| r.is_err()) => State::Settle(Step::Analyze, 0),
            State::Running(s) if app.phase == Phase::Idle => State::Settle(s, 0),
            State::Settle(s, n) if n < 10 => State::Settle(s, n + 1),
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
                let name = if s == Step::Analyze { "analyzed.bmp" } else { "muxed.bmp" };
                let _ = std::fs::write(dir.join(name), bmp(&img));
                let log: Vec<&str> = app.log.iter().map(|(_, l)| l.as_str()).collect();
                let _ = std::fs::write(dir.join("log.txt"), log.join("\n"));
                match (&app.smoke.out, s) {
                    (Some(out), Step::Analyze) if app.can_mux() => {
                        app.output = out.display().to_string();
                        app.replan();
                        app.start_mux(true);
                        State::Running(Step::Mux)
                    }
                    _ => {
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                        State::Done
                    }
                }
            }
            s => s,
        };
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
