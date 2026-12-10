//! Layout: inputs and options on the left, plot and plan/result in the middle, progress and log at
//! the bottom.

use crate::app::{App, CODECS, ChartMode, LogKind, Slot};
use driftless_core::report;
use eframe::egui::{self, Color32, RichText};
use std::path::PathBuf;

const GOOD: Color32 = Color32::from_rgb(80, 200, 120);
const WARN: Color32 = Color32::from_rgb(230, 180, 60);
const BAD: Color32 = Color32::from_rgb(235, 90, 80);

pub fn draw(ctx: &egui::Context, app: &mut App) {
    egui::TopBottomPanel::bottom("log").resizable(true).default_height(190.0).min_height(90.0).show(ctx, |ui| {
        progress(ui, app);
        log(ui, app);
    });
    egui::SidePanel::left("inputs").resizable(true).default_width(430.0).min_width(360.0).show(ctx, |ui| {
        egui::ScrollArea::vertical().show(ui, |ui| inputs(ui, app));
    });
    egui::CentralPanel::default().show(ctx, |ui| {
        ui.horizontal(|ui| {
            ui.selectable_value(&mut app.chart, ChartMode::Residual, "Offset steps (ms)")
                .on_hover_text("Each probe's offset minus the single-offset fit: edit steps show as levels.");
            ui.selectable_value(&mut app.chart, ChartMode::Offset, "Raw offset (s)")
                .on_hover_text("Target time minus donor time: a slope means a speed difference.");
        });
        let h = (ui.available_height() * 0.58).max(200.0);
        ui.allocate_ui(egui::vec2(ui.available_width(), h), |ui| crate::chart::show(ui, app));
        ui.separator();
        egui::ScrollArea::vertical().id_salt("summary").show(ui, |ui| summary(ui, app));
    });
    if app.confirm_overwrite {
        confirm(ctx, app);
    }
}

fn hint(ui: &mut egui::Ui, s: &str) {
    ui.label(RichText::new(s).weak().small());
}

/// One file row: label, path field, browse button, probe summary. Returns the row's rect (drop target).
fn file_row(ui: &mut egui::Ui, app: &mut App, slot: Slot) -> egui::Rect {
    let (title, help) = match slot {
        Slot::Target => ("Target", "the release whose video you keep"),
        Slot::Donor => ("Donor", "a release or audio file with the dub"),
    };
    let busy = app.busy();
    ui.group(|ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.label(RichText::new(title).strong());
            hint(ui, help);
        });
        let mut commit = false;
        #[cfg_attr(not(windows), allow(unused_mut))]
        let mut picked: Option<PathBuf> = None;
        ui.horizontal(|ui| {
            #[cfg(windows)]
            {
                let r = ui.add_enabled(!busy, egui::Button::new("Browse…"));
                if r.clicked() {
                    picked = browse(app.settings.last_dir.as_deref());
                }
            }
            let text = match slot {
                Slot::Target => &mut app.target,
                Slot::Donor => &mut app.donor,
            };
            let r = ui.add_enabled(
                !busy,
                egui::TextEdit::singleline(text).hint_text("path, or drop a file here").desired_width(f32::INFINITY),
            );
            commit = r.lost_focus();
        });
        if let Some(p) = picked {
            app.set_path(slot, p);
        } else if commit {
            let changed = app.info(slot).is_none_or(|m| {
                m.path.as_path()
                    != std::path::Path::new(match slot {
                        Slot::Target => app.target.trim(),
                        Slot::Donor => app.donor.trim(),
                    })
            });
            if changed {
                app.probe(slot);
            }
        }
        let info = match slot {
            Slot::Target => &app.target_info,
            Slot::Donor => &app.donor_info,
        };
        match info {
            Some(Ok(m)) => {
                ui.label(RichText::new(report::media_line(m)).small());
            }
            Some(Err(e)) => {
                ui.colored_label(BAD, e);
            }
            None => {
                let empty = match slot {
                    Slot::Target => app.target.trim().is_empty(),
                    Slot::Donor => app.donor.trim().is_empty(),
                };
                if !empty {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        hint(ui, "reading streams…");
                    });
                }
            }
        }
    })
    .response
    .rect
}

#[cfg(windows)]
fn browse(dir: Option<&std::path::Path>) -> Option<PathBuf> {
    let mut d = rfd::FileDialog::new()
        .add_filter("Media", driftless_core::probe::MEDIA_EXTENSIONS)
        .add_filter("All files", &["*"]);
    if let Some(dir) = dir {
        d = d.set_directory(dir);
    }
    d.pick_file()
}

fn inputs(ui: &mut egui::Ui, app: &mut App) {
    ui.add_space(4.0);
    let t = file_row(ui, app, Slot::Target);
    let d = file_row(ui, app, Slot::Donor);
    app.drop_rects = [Some(t), Some(d)];
    ui.add_space(6.0);

    let busy = app.busy();
    let mut replan = false;
    let planned = app.plan.as_ref().and_then(|p| p.as_ref().ok());
    let default_out = planned.map(|p| p.output.display().to_string()).unwrap_or_else(|| "next to the target".into());
    let default_lang = planned
        .and_then(|p| p.donors.first()?.audio.first()?.language.clone())
        .unwrap_or_else(|| "from the track or file name".into());

    ui.label(RichText::new("Output").strong());
    ui.horizontal(|ui| {
        #[cfg(windows)]
        if ui.add_enabled(!busy, egui::Button::new("Save as…")).clicked() {
            let planned = app.plan.as_ref().and_then(|p| p.as_ref().ok()).map(|p| p.output.clone());
            let mut dlg = rfd::FileDialog::new().add_filter("Matroska", &["mkv"]);
            if let Some(p) = &planned {
                if let Some(dir) = p.parent() {
                    dlg = dlg.set_directory(dir);
                }
                if let Some(n) = p.file_name() {
                    dlg = dlg.set_file_name(n.to_string_lossy());
                }
            }
            if let Some(p) = dlg.save_file() {
                app.output = p.display().to_string();
                replan = true;
            }
        }
        let r = ui.add_enabled(
            !busy,
            egui::TextEdit::singleline(&mut app.output).hint_text(&default_out).desired_width(f32::INFINITY),
        );
        replan |= r.lost_focus();
    });
    ui.add_space(6.0);

    egui::Grid::new("options").num_columns(2).spacing([12.0, 6.0]).show(ui, |ui| {
        ui.label("Dub track").on_hover_text("Donor audio track to add. Changing it needs a new analysis.");
        let tracks: Vec<(usize, String)> = app
            .info(Slot::Donor)
            .map(|m| m.audio.iter().map(|a| (a.order, a.describe())).collect())
            .unwrap_or_default();
        let current = match app.dub_track {
            None => "auto (a language the target lacks)".to_string(),
            Some(i) => tracks.iter().find(|t| t.0 == i).map(|t| t.1.clone()).unwrap_or_else(|| format!("#{i}")),
        };
        let before = app.dub_track;
        ui.add_enabled_ui(!busy && !tracks.is_empty(), |ui| {
            egui::ComboBox::from_id_salt("dub").width(260.0).selected_text(current).show_ui(ui, |ui| {
                ui.selectable_value(&mut app.dub_track, None, "auto");
                for (i, d) in &tracks {
                    ui.selectable_value(&mut app.dub_track, Some(*i), d);
                }
            });
        });
        if app.dub_track != before && app.analysis.is_some() {
            app.invalidate();
            app.log(LogKind::Warn, "Dub track changed: analyze again.".into());
        }
        ui.end_row();

        ui.label("Language").on_hover_text("ISO code or name for the new track, e.g. ger or German.");
        replan |= ui
            .add_enabled(!busy, egui::TextEdit::singleline(&mut app.lang).hint_text(&default_lang).desired_width(200.0))
            .lost_focus();
        ui.end_row();

        ui.label("Codec").on_hover_text(
            "auto: copy the original packets when nothing is stretched, spliced or filled, else FLAC (lossless).",
        );
        let before = app.settings.codec;
        ui.add_enabled_ui(!busy, |ui| {
            egui::ComboBox::from_id_salt("codec").selected_text(app.codec_name()).show_ui(ui, |ui| {
                for (i, c) in CODECS.iter().enumerate() {
                    ui.selectable_value(&mut app.settings.codec, i, *c);
                }
            });
        });
        replan |= app.settings.codec != before;
        ui.end_row();

        ui.label("Nudge").on_hover_text("Shift the dub by hand; positive = later. Normally 0.");
        replan |= ui
            .add_enabled(
                !busy,
                egui::DragValue::new(&mut app.nudge_ms).speed(1.0).range(-10_000.0..=10_000.0).suffix(" ms"),
            )
            .changed();
        ui.end_row();

        ui.label("Verify threshold").on_hover_text("Verification passes if 90 % of probes are within this.");
        ui.add_enabled(
            !busy,
            egui::DragValue::new(&mut app.settings.threshold_ms).speed(1.0).range(5.0..=500.0).suffix(" ms"),
        );
        ui.end_row();
    });
    ui.add_space(4.0);
    ui.add_enabled_ui(!busy, |ui| {
        replan |= ui
            .checkbox(&mut app.settings.fill, "Fill gaps with the original audio")
            .on_hover_text("Where the donor has no audio (cut scenes, before the start, after the end). Off: silence.")
            .changed();
        replan |= ui.checkbox(&mut app.settings.default, "Make the new track the default").changed();
        replan |= ui
            .checkbox(&mut app.linear, "One offset only (ignore edit steps)")
            .on_hover_text("For diagnosis; the segmented plan is normally better.")
            .changed();
    });
    if replan {
        app.replan();
    }

    ui.add_space(10.0);
    ui.horizontal(|ui| {
        let big = |s: &str| egui::Button::new(RichText::new(s).size(16.0)).min_size(egui::vec2(120.0, 34.0));
        if ui.add_enabled(app.can_analyze(), big("Analyze")).clicked() {
            app.start_analysis();
        }
        if ui.add_enabled(app.can_mux(), big("Mux + verify")).clicked() {
            app.ask_mux();
        }
        if app.busy() && ui.add(big("Cancel")).clicked() {
            app.cancel();
        }
    });
}

fn summary(ui: &mut egui::Ui, app: &App) {
    if let Some(r) = &app.result {
        let (s, c) = if r.pass { ("PASS", GOOD) } else { ("FAIL", BAD) };
        ui.label(RichText::new(format!(" {s} ")).size(20.0).strong().color(Color32::BLACK).background_color(c));
        if let Some(p) = &r.file {
            ui.label(format!("file: {}", p.display()));
        }
        for l in report::verification_lines(&r.verification) {
            let line = RichText::new(l.clone()).monospace();
            ui.label(if l.contains("FAIL") { line.color(BAD) } else { line });
        }
        return;
    }
    match (&app.plan, &app.analysis, app.info(Slot::Donor)) {
        (Some(Ok(p)), Some(a), Some(d)) => {
            ui.label(RichText::new(format!("speed {}", a.speed.describe())).strong());
            ui.label(RichText::new(report::stats_line("1 offset", &a.linear_stats)).monospace());
            if a.segments.len() > 1 {
                ui.label(RichText::new(report::stats_line("segments", &a.stats)).monospace());
            }
            for w in &a.warnings {
                ui.colored_label(WARN, format!("⚠ {w}"));
            }
            ui.add_space(4.0);
            let t = app.info(Slot::Target).expect("plan implies a probed target");
            for l in report::plan_lines(p, t, std::slice::from_ref(d)) {
                ui.label(RichText::new(l).monospace());
            }
        }
        (Some(Err(e)), _, _) => {
            ui.colored_label(BAD, format!("plan: {e}"));
        }
        _ => {
            ui.label(RichText::new("How it works").strong());
            for l in [
                "1. Target: the release whose video you keep.",
                "2. Donor: a release (or audio file) with the dub. Drop files onto the window.",
                "3. Analyze measures speed, offset and edit steps (cut or added scenes).",
                "4. Check the plan and options, then Mux + verify.",
                "5. The new track is re-measured against the target; the file is kept only if it passes.",
            ] {
                ui.label(l);
            }
        }
    }
}

fn progress(ui: &mut egui::Ui, app: &App) {
    ui.add_space(4.0);
    let text = if app.stage.is_empty() { "idle".to_string() } else { app.stage.clone() };
    let bar = egui::ProgressBar::new(app.fraction.clamp(0.0, 1.0) as f32).text(text);
    ui.add(if app.busy() { bar.animate(true) } else { bar });
}

fn log(ui: &mut egui::Ui, app: &App) {
    egui::ScrollArea::vertical().stick_to_bottom(true).auto_shrink([false, false]).show(ui, |ui| {
        for (k, l) in &app.log {
            let t = RichText::new(l).monospace();
            ui.label(match k {
                LogKind::Normal => t,
                LogKind::Dim => t.weak(),
                LogKind::Good => t.color(GOOD),
                LogKind::Warn => t.color(WARN),
                LogKind::Bad => t.color(BAD),
            });
        }
    });
}

fn confirm(ctx: &egui::Context, app: &mut App) {
    let out = app.plan.as_ref().and_then(|p| p.as_ref().ok()).map(|p| p.output.display().to_string());
    let mut choice = None;
    egui::Modal::new(egui::Id::new("overwrite")).show(ctx, |ui| {
        ui.set_width(460.0);
        ui.heading("Overwrite?");
        ui.label(format!("{} already exists.", out.unwrap_or_default()));
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            if ui.button("Overwrite").clicked() {
                choice = Some(true);
            }
            if ui.button("Cancel").clicked() {
                choice = Some(false);
            }
        });
    });
    match choice {
        Some(true) => app.start_mux(true),
        Some(false) => app.confirm_overwrite = false,
        None => {}
    }
}
