//! driftless desktop GUI (egui). Windows is the main target: one .exe, no console window, native
//! file dialogs; ffmpeg/ffprobe next to the .exe or on PATH. Usage: `driftless-gui [TARGET [DONOR...]]`.
#![cfg_attr(windows, windows_subsystem = "windows")]

mod app;
mod batch;
mod lanes;
mod player;
mod smoke;
mod steps;
mod system;
mod theme;
mod timeline;
mod ui;

use std::path::PathBuf;

/// The window and taskbar icon (assets/icon, see DESIGN.md).
fn icon() -> eframe::egui::IconData {
    eframe::icon_data::from_png_bytes(include_bytes!("../../../assets/icon/icon-256.png")).expect("icon PNG")
}

fn main() -> eframe::Result {
    let files: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).collect();
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_title(format!("driftless {}", driftless_core::VERSION))
            .with_inner_size([1440.0, 900.0])
            .with_min_inner_size([1100.0, 680.0])
            .with_drag_and_drop(true)
            .with_icon(icon()),
        ..Default::default()
    };
    eframe::run_native("driftless", options, Box::new(move |cc| Ok(Box::new(app::App::new(cc, files)))))
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_icon_decodes() {
        let icon = super::icon();
        assert_eq!((icon.width, icon.height), (256, 256));
    }
}
