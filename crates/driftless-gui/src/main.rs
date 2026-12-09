//! driftless desktop GUI (egui). Windows is the main target: one .exe, no console window, native
//! file dialogs; ffmpeg/ffprobe next to the .exe or on PATH. Usage: `driftless-gui [TARGET [DONOR]]`.
#![cfg_attr(windows, windows_subsystem = "windows")]

mod app;
mod chart;
mod smoke;
mod ui;

use std::path::PathBuf;

fn main() -> eframe::Result {
    let mut args = std::env::args_os().skip(1).map(PathBuf::from);
    let (target, donor) = (args.next(), args.next());
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_title("driftless")
            .with_inner_size([1280.0, 840.0])
            .with_min_inner_size([960.0, 600.0])
            .with_drag_and_drop(true),
        ..Default::default()
    };
    eframe::run_native("driftless", options, Box::new(move |cc| Ok(Box::new(app::App::new(cc, target, donor)))))
}
