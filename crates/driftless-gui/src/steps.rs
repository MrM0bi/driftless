//! The left panel: one step at a time (sources, analysis, output and verify).

use crate::app::{App, DefaultPick, LogKind, MUXERS, Phase, Step};
use crate::theme::{self, icon};
use driftless_core::analyze::SegmentOptions;
use driftless_core::fit::DriftMode;
use driftless_core::lang;
use driftless_core::plan::{Kind, Source};
use driftless_core::probe::{AudioStream, MediaInfo, SubtitleStream};
use driftless_core::report::hms;
use driftless_core::verify::Verdict;
use eframe::egui::{self, Color32, RichText, Sense, Stroke, vec2};
use std::path::PathBuf;

pub fn show(ui: &mut egui::Ui, app: &mut App) {
    ui.add_space(4.0);
    match app.step {
        Step::Sources => sources(ui, app),
        Step::Analysis => analysis(ui, app),
        Step::Output => output(ui, app),
    }
}

fn heading(ui: &mut egui::Ui, text: &str) {
    ui.label(RichText::new(text).size(19.0).strong());
    ui.add_space(2.0);
}

fn lang_name(code: Option<&str>) -> String {
    code.and_then(lang::normalize).map(|l| l.name.to_string()).unwrap_or_else(|| "Unknown language".into())
}

fn codec_label(c: &str) -> String {
    match c {
        "eac3" => "E-AC3".into(),
        "ac3" => "AC3".into(),
        "aac" => "AAC".into(),
        "truehd" => "TrueHD".into(),
        "dts" => "DTS".into(),
        "subrip" | "srt" => "SRT".into(),
        "hdmv_pgs_subtitle" => "PGS".into(),
        "dvd_subtitle" => "VobSub".into(),
        "mov_text" => "MP4 text".into(),
        c => c.to_uppercase(),
    }
}

fn channels(n: u32) -> &'static str {
    match n {
        1 => "1.0",
        2 => "2.0",
        6 => "5.1",
        8 => "7.1",
        _ => "multi",
    }
}

fn audio_text(a: &AudioStream, guessed: Option<&str>) -> (String, bool) {
    match (&a.language, guessed) {
        (Some(l), _) => (format!("{} · {} {}", lang_name(Some(l)), codec_label(&a.codec), channels(a.channels)), false),
        (None, Some(g)) => {
            (format!("{} · {} {}", lang_name(Some(g)), codec_label(&a.codec), channels(a.channels)), true)
        }
        (None, None) => (format!("Unknown language · {} {}", codec_label(&a.codec), channels(a.channels)), false),
    }
}

fn sub_text(s: &SubtitleStream) -> String {
    let forced = if s.forced { " (forced)" } else { "" };
    format!("{} subtitles{forced} · {}", lang_name(s.language.as_deref()), codec_label(&s.codec))
}

/// One track row: checkbox, id, description, note on the right.
/// Which track the analysis measures: used (`on`), and whether driftless chose it (`auto`).
#[derive(Clone, Copy)]
struct AnalysisPill {
    on: bool,
    auto: bool,
}

/// An audio track row with the "analysis" pill. Returns (tick changed, pill clicked).
#[allow(clippy::too_many_arguments)]
fn audio_row(
    ui: &mut egui::Ui,
    on: &mut bool,
    id: &str,
    text: &str,
    note: &str,
    enabled: bool,
    pill: AnalysisPill,
) -> (bool, bool) {
    let (mut changed, mut clicked) = (false, false);
    ui.horizontal(|ui| {
        ui.add_enabled_ui(enabled, |ui| {
            changed = ui.checkbox(on, "").changed();
        });
        ui.label(RichText::new(id).monospace().color(theme::FAINT));
        let label = ui.label(RichText::new(text).color(if *on { theme::TEXT } else { theme::MUTED }));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let (fill, stroke, color) = match (pill.on, pill.auto) {
                (true, false) => (theme::SELECT, Stroke::new(1.0_f32, theme::ACCENT), theme::TEXT),
                (true, true) => (Color32::TRANSPARENT, Stroke::new(1.0_f32, theme::ACCENT), theme::TEXT_2),
                _ => (Color32::TRANSPARENT, Stroke::new(1.0_f32, theme::LINE_SOFT), theme::FAINT),
            };
            let b = egui::Button::new(RichText::new("analysis").size(11.5).color(color))
                .fill(fill)
                .stroke(stroke)
                .corner_radius(10)
                .min_size(vec2(0.0, 22.0));
            let tip = match (pill.on, pill.auto) {
                (true, true) => {
                    "Measured against: chosen automatically (a language both sides share). Click to pin it."
                }
                (true, false) => "Measured against: your choice. Click to let driftless choose again.",
                _ => "Use this track for the analysis (same language on both sides measures best)",
            };
            clicked = ui.add_enabled(enabled, b).on_hover_text(tip).clicked();
            row_note(ui, note, &label);
        });
    });
    (changed, clicked)
}

fn track_row(ui: &mut egui::Ui, on: &mut bool, id: &str, text: &str, note: &str, enabled: bool) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.add_enabled_ui(enabled, |ui| {
            changed = ui.checkbox(on, "").changed();
        });
        ui.label(RichText::new(id).monospace().color(theme::FAINT));
        let label = ui.label(RichText::new(text).color(if *on { theme::TEXT } else { theme::MUTED }));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            row_note(ui, note, &label);
        });
    });
    changed
}

/// A track row's note, right-aligned: shown when it fits between the track text and the row's end,
/// otherwise moved into the track text's tooltip (narrow window, long track text).
fn row_note(ui: &mut egui::Ui, note: &str, label: &egui::Response) {
    if note.is_empty() {
        return;
    }
    let font = egui::TextStyle::Body.resolve(ui.style());
    let w = ui.painter().layout_no_wrap(note.to_string(), font, theme::MUTED).size().x;
    if w + 12.0 <= ui.available_width() {
        ui.label(RichText::new(note).color(theme::MUTED));
    } else {
        label.clone().on_hover_text(note);
    }
}

fn card(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::new()
        .fill(theme::RAISED)
        .stroke(Stroke::new(1.0_f32, theme::LINE))
        .corner_radius(theme::CARD_RADIUS)
        .inner_margin(12)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui);
        });
}

/// Card header: role, file name, remove button. Returns true when remove was clicked.
fn card_header(ui: &mut egui::Ui, role: &str, color: Color32, name: &str, enabled: bool) -> bool {
    let mut remove = false;
    ui.horizontal(|ui| {
        let (r, _) = ui.allocate_exact_size(vec2(8.0, 14.0), Sense::hover());
        ui.painter().circle_filled(r.center(), 4.0, color);
        ui.label(RichText::new(role.to_uppercase()).size(11.0).strong().color(color).extra_letter_spacing(0.7));
        // Truncated (full name on hover), leaving room for the remove button: a long file name
        // must not widen the panel.
        ui.scope(|ui| {
            ui.set_max_width((ui.available_width() - 34.0).max(40.0));
            ui.add(egui::Label::new(RichText::new(name).strong()).truncate()).on_hover_text(name);
        });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.add_enabled_ui(enabled, |ui| {
                remove = theme::icon_button(ui, vec2(24.0, 24.0), None, "Remove", icon::cross).clicked();
            });
        });
    });
    remove
}

fn media_meta(m: &MediaInfo) -> String {
    match &m.video {
        Some(v) => format!(
            "{} · {} {}×{} · {}",
            hms(m.duration),
            codec_label(&v.codec),
            v.width,
            v.height,
            v.fps.map(|f| format!("{:.3} fps", f.to_f64()).replace(".000", "")).unwrap_or_default()
        ),
        None => format!("{} · audio only", hms(m.duration)),
    }
}

fn probe_state(ui: &mut egui::Ui, info: &Option<Result<MediaInfo, String>>) -> bool {
    match info {
        None => {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(RichText::new("reading tracks…").color(theme::MUTED));
            });
            false
        }
        Some(Err(e)) => {
            ui.label(RichText::new(e).color(theme::BAD));
            false
        }
        Some(Ok(_)) => true,
    }
}

fn browse(dir: Option<&std::path::Path>) -> Vec<PathBuf> {
    let mut d = rfd::FileDialog::new()
        .add_filter("Media", driftless_core::probe::MEDIA_EXTENSIONS)
        .add_filter("All files", &["*"]);
    if let Some(dir) = dir {
        d = d.set_directory(dir);
    }
    d.pick_files().unwrap_or_default()
}

/// Drop zone with a browse button (the system's file dialog) and, outside Windows, a path field
/// (for desktops without a file dialog portal).
fn drop_zone(ui: &mut egui::Ui, app: &mut App, text: &str) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let hovering = ui.ctx().input(|i| !i.raw.hovered_files.is_empty());
    egui::Frame::new()
        .stroke(Stroke::new(1.0_f32, if hovering { theme::ACCENT } else { theme::LINE }))
        .corner_radius(theme::CARD_RADIUS)
        .inner_margin(14)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.vertical_centered(|ui| {
                ui.label(RichText::new(text).color(theme::MUTED));
                if ui.button("Browse…").clicked() {
                    out = browse(app.settings.last_dir.as_deref());
                }
                #[cfg(not(windows))]
                {
                    let id = ui.id().with("path");
                    let mut s: String = ui.data_mut(|d| d.get_temp(id).unwrap_or_default());
                    let r = ui.add(
                        egui::TextEdit::singleline(&mut s)
                            .vertical_align(egui::Align::Center)
                            .hint_text(theme::hint("or type a path and press Enter"))
                            .desired_width(f32::INFINITY),
                    );
                    if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) && !s.trim().is_empty() {
                        out.push(PathBuf::from(s.trim()));
                        s.clear();
                    }
                    ui.data_mut(|d| d.insert_temp(id, s));
                    let _ = &app;
                }
            });
        });
    out
}

fn sources(ui: &mut egui::Ui, app: &mut App) {
    heading(ui, "Sources");
    ui.label(
        RichText::new("Tick the tracks the output should have. Donor tracks are placed in sync after the analysis.")
            .color(theme::MUTED),
    );
    ui.add_space(6.0);
    let busy = app.busy();
    let mut changed = false;

    // Target.
    match &mut app.target {
        None => {
            let files = drop_zone(ui, app, "Drop the target here: the release whose picture you keep");
            app.add_files(files);
        }
        Some(t) => {
            let mut remove = false;
            let name = t.name();
            let info = t.info.clone();
            let effective = app.effective_target_ref();
            let pinned = app.target_ref;
            let mut pick_ref: Option<Option<usize>> = None;
            card(ui, |ui| {
                remove = card_header(ui, "Target", theme::TEXT_2, &name, !busy);
                if probe_state(ui, &info) {
                    let m = info.as_ref().unwrap().as_ref().unwrap();
                    ui.label(RichText::new(format!("{} · picture kept as is", media_meta(m))).color(theme::MUTED));
                    for (k, a) in m.audio.iter().enumerate() {
                        let (text, _) = audio_text(a, None);
                        let note = if a.default { "default" } else { "" };
                        if let Some(on) = app.target_audio.get_mut(k) {
                            let pill = AnalysisPill { on: effective == Some(k), auto: pinned.is_none() };
                            let (c, clicked) = audio_row(ui, on, &format!("a{k}"), &text, note, !busy, pill);
                            changed |= c;
                            if clicked {
                                pick_ref = Some(if pinned == Some(k) { None } else { Some(k) });
                            }
                        }
                    }
                    for (k, s) in m.subtitles.iter().enumerate() {
                        if let Some(on) = app.target_subs.get_mut(k) {
                            changed |= track_row(ui, on, &format!("s{k}"), &sub_text(s), "", !busy);
                        }
                    }
                }
            });
            if remove {
                app.remove_target();
                return;
            }
            if let Some(r) = pick_ref {
                app.set_target_ref(r);
            }
        }
    }
    ui.add_space(4.0);

    // Donors.
    let mut remove = None;
    let mut pick_donor_ref: Option<(usize, Option<usize>)> = None;
    for i in 0..app.donors.len() {
        let target = app.target_info().cloned();
        // The donor track the analysis correlates: pinned, measured, or what the core will pick.
        let donor_ref = app.effective_donor_ref(i);
        let d = &mut app.s.donors[i];
        let donor_pinned = d.ref_track;
        let name = d.src.name();
        let info = d.src.info.clone();
        let guessed = lang::guess_from_filename(&d.src.path).map(|l| l.bib);
        let analyzed = d.analysis.is_some();
        card(ui, |ui| {
            if card_header(ui, &format!("Donor {}", i + 1), theme::donor(i), &name, !busy) {
                remove = Some(i);
            }
            if probe_state(ui, &info) {
                let m = info.as_ref().unwrap().as_ref().unwrap();
                let mut meta = media_meta(m);
                if analyzed {
                    meta.push_str(" · analyzed");
                }
                ui.label(RichText::new(meta).color(theme::MUTED));
                let have: Vec<&str> = target
                    .as_ref()
                    .map(|t| t.audio.iter().filter_map(|a| a.language.as_deref()).collect())
                    .unwrap_or_default();
                for (k, a) in m.audio.iter().enumerate() {
                    let (text, from_name) = audio_text(a, guessed);
                    let note = if from_name {
                        "language from file name"
                    } else if a.language.as_deref().is_some_and(|l| have.contains(&l)) {
                        "target has it"
                    } else {
                        ""
                    };
                    if let Some(on) = d.audio.get_mut(k) {
                        let pill = AnalysisPill { on: donor_ref == Some(k), auto: donor_pinned.is_none() };
                        let (c, clicked) = audio_row(ui, on, &format!("a{k}"), &text, note, !busy, pill);
                        changed |= c;
                        if clicked {
                            pick_donor_ref = Some((i, if donor_pinned == Some(k) { None } else { Some(k) }));
                        }
                    }
                }
                for (k, s) in m.subtitles.iter().enumerate() {
                    if let Some(on) = d.subs.get_mut(k) {
                        changed |= track_row(ui, on, &format!("s{k}"), &sub_text(s), "retimed", !busy);
                    }
                }
            }
        });
        ui.add_space(4.0);
    }
    if let Some((i, r)) = pick_donor_ref {
        app.set_donor_ref(i, r);
    }
    if let Some(i) = remove {
        app.remove_donor(i);
    }
    if app.target.is_some() && !busy {
        let files = drop_zone(ui, app, "Drop another donor here");
        for f in files {
            app.add_donor(f);
        }
    }
    if changed {
        app.replan();
    }

    ui.add_space(10.0);
    if app.phase == Phase::Analyzing {
        progress(ui, app);
        return;
    }
    let active = app.active_donors();
    let added: usize =
        active.iter().map(|&i| app.donors[i].audio.iter().chain(&app.donors[i].subs).filter(|x| **x).count()).sum();
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(format!(
                "{} donor{} · {added} track{} added",
                active.len(),
                if active.len() == 1 { "" } else { "s" },
                if added == 1 { "" } else { "s" }
            ))
            .color(theme::MUTED),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if app.analyzed() {
                if ui.add(theme::primary("Next: analysis")).clicked() {
                    app.step = Step::Analysis;
                }
            } else if ui.add_enabled(app.can_analyze(), theme::primary("Analyze")).clicked() {
                app.start_analysis();
            }
        });
    });
    if app.target.is_none() {
        ui.label(RichText::new("Start with the target, then add one or more donors.").color(theme::FAINT));
    } else if active.is_empty() && !app.donors.is_empty() {
        ui.label(RichText::new("Tick at least one donor track.").color(theme::FAINT));
    }
}

pub fn progress(ui: &mut egui::Ui, app: &mut App) {
    card(ui, |ui| {
        ui.label(if app.stage.is_empty() { "starting…".to_string() } else { app.stage.clone() });
        ui.add(egui::ProgressBar::new(app.fraction.clamp(0.0, 1.0) as f32).desired_height(6.0));
        ui.horizontal(|ui| {
            let note = if app.phase == Phase::Batch {
                "Each output is written only if it verifies; Cancel stops the queue."
            } else {
                "Previous steps stay as they are; the output is written only if it verifies."
            };
            ui.label(RichText::new(note).color(theme::FAINT).size(11.5));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.add(theme::secondary("Cancel")).clicked() {
                    app.cancel();
                }
            });
        });
    });
}

/// Sensitivity slider and drift choice for segment settings `seg`; true when changed.
fn seg_controls(ui: &mut egui::Ui, id: impl std::hash::Hash + Copy, seg: &mut SegmentOptions) -> bool {
    let mut changed = false;
    // Two rows, labels in one column, so nothing wraps on a narrow panel.
    egui::Grid::new(("seg-grid", id)).num_columns(2).spacing([10.0, 6.0]).show(ui, |ui| {
        ui.label(RichText::new("Sensitivity").color(theme::MUTED)).on_hover_text(
            "How eagerly the offset is split into segments: far left one offset for the whole film, \
             far right every change the measurements show.",
        );
        ui.horizontal(|ui| {
            ui.label(RichText::new("one offset").size(12.0).color(theme::FAINT));
            ui.spacing_mut().slider_width = 130.0;
            // The rail in the line colour (the theme's widget fill matches the card).
            ui.visuals_mut().widgets.inactive.bg_fill = theme::LINE;
            changed |= ui
                .add(
                    egui::Slider::new(&mut seg.sensitivity, 0.0..=1.0)
                        .show_value(false)
                        .step_by(0.05)
                        .trailing_fill(true),
                )
                .on_hover_text(format!("{:.2} (default 0.50)", seg.sensitivity))
                .changed();
            ui.label(RichText::new("every change").size(12.0).color(theme::FAINT));
        });
        ui.end_row();
        ui.label(RichText::new("Drift").color(theme::MUTED)).on_hover_text(
            "An offset that changes slowly inside a segment (a dub made at a slightly different rate). \
             Auto follows it where it clearly fits the measurements.",
        );
        let label = |d: DriftMode| match d {
            DriftMode::Auto => "auto",
            DriftMode::Off => "off",
            DriftMode::On => "always",
        };
        egui::ComboBox::from_id_salt(("drift", id)).width(80.0).selected_text(label(seg.drift)).show_ui(ui, |ui| {
            for d in [DriftMode::Auto, DriftMode::Off, DriftMode::On] {
                changed |= ui.selectable_value(&mut seg.drift, d, label(d)).changed();
            }
        });
        ui.end_row();
    });
    changed
}

/// The analysis defaults (every donor without its own settings) and the advanced numbers.
fn analysis_settings(ui: &mut egui::Ui, app: &mut App) {
    let busy = app.busy();
    egui::CollapsingHeader::new(RichText::new("Analysis settings").color(theme::MUTED))
        .id_salt("analysis-settings")
        .show(ui, |ui| {
            ui.add_enabled_ui(!busy, |ui| {
                let mut a = app.settings.analysis;
                ui.label(RichText::new("Defaults for every donor").size(12.0).color(theme::FAINT));
                seg_controls(ui, "seg-default", &mut a.seg);
                egui::Grid::new("analysis-advanced").num_columns(2).spacing([12.0, 6.0]).show(ui, |ui| {
                    ui.label("Measurements per segment").on_hover_text("Fewest agreeing measurements a segment needs.");
                    ui.add(egui::DragValue::new(&mut a.seg.min_probes).range(1..=50).suffix(" or more"));
                    ui.end_row();
                    ui.label("Shortest segment");
                    ui.add(egui::DragValue::new(&mut a.seg.min_length).range(0.0..=1800.0).speed(1.0).suffix(" s"));
                    ui.end_row();
                    ui.label("Measurement confidence").on_hover_text(
                        "Correlation a measurement needs to count (0.25 by default). Needs a new analysis.",
                    );
                    ui.add(egui::DragValue::new(&mut a.min_confidence).range(0.05..=0.9).speed(0.01).fixed_decimals(2));
                    ui.end_row();
                    ui.label("Measure every").on_hover_text("Needs a new analysis.");
                    ui.add(egui::DragValue::new(&mut a.probe_step).range(2.0..=60.0).speed(0.5).suffix(" s"));
                    ui.end_row();
                    ui.label("Measurement window").on_hover_text("Needs a new analysis.");
                    ui.add(egui::DragValue::new(&mut a.probe_window).range(4.0..=60.0).speed(0.5).suffix(" s"));
                    ui.end_row();
                });
                ui.horizontal(|ui| {
                    if ui.button("Reset to defaults").clicked() {
                        a = driftless_core::session::AnalysisSettings::default();
                    }
                    ui.label(
                        RichText::new("Confidence, interval and window need a new analysis; the rest applies at once.")
                            .size(12.0)
                            .color(theme::FAINT),
                    );
                });
                app.set_analysis_settings(a);
            });
        });
}

fn analysis(ui: &mut egui::Ui, app: &mut App) {
    heading(ui, "Analysis");
    let busy = app.busy();
    let mut replan = false;
    analysis_settings(ui, app);

    let missing: Vec<usize> = app.active_donors().into_iter().filter(|&i| app.donors[i].analysis.is_none()).collect();
    if !missing.is_empty() {
        let names: Vec<String> = missing.iter().map(|i| format!("D{}", i + 1)).collect();
        ui.horizontal(|ui| {
            ui.label(RichText::new(format!("{} not analyzed yet.", names.join(", "))).color(theme::WARN_TEXT));
            if ui.add_enabled(app.can_analyze(), egui::Button::new("Analyze")).clicked() {
                app.start_analysis();
            }
        });
    }

    // One card per analyzed donor: what was measured, and what tunes its sync.
    for i in app.active_donors() {
        if app.donors[i].analysis.is_none() {
            continue;
        }
        let name = app.donors[i].src.name();
        card(ui, |ui| {
            let d = &mut app.donors[i];
            let a = d.analysis.as_ref().unwrap();
            ui.horizontal(|ui| {
                let (r, _) = ui.allocate_exact_size(vec2(8.0, 14.0), Sense::hover());
                ui.painter().circle_filled(r.center(), 4.0, theme::donor(i));
                ui.add(egui::Label::new(RichText::new(format!("D{} {name}", i + 1)).color(theme::donor(i))).truncate())
                    .on_hover_text(&name);
            });
            let segs = a.segments.len();
            let drifting = a.segments.iter().filter(|s| s.drift != 0.0).count();
            let what = match (segs, drifting) {
                (1, 0) => format!("one offset, {:+.3} s", a.segments[0].offset),
                (1, _) => format!("one drifting offset, {:+.3} s", a.segments[0].offset),
                (n, 0) => format!("{n} segments"),
                (n, k) => format!("{n} segments, {k} drifting"),
            };
            ui.label(RichText::new(format!("Speed {}, {what}", a.speed.describe())).size(15.0));
            let st = &a.stats;
            ui.label(
                RichText::new(format!(
                    "median {:.1} ms · p95 {:.1} ms · {:.0} % in tolerance",
                    st.median_abs_ms,
                    st.p95_abs_ms,
                    st.within_tolerance * 100.0
                ))
                .monospace()
                .color(theme::MUTED),
            );
            let gaps = a.gaps.len();
            if gaps > 0 {
                let secs: f64 = a.gaps.iter().map(|g| g.end - g.start).sum();
                ui.label(
                    RichText::new(format!("{gaps} stretch(es) without dub, {secs:.0} s in total")).color(theme::MUTED),
                );
            }
            for w in a.warnings.iter().filter(|w| w.starts_with("frame rates") || w.starts_with("speed is not")) {
                ui.label(RichText::new(w).color(theme::MUTED).size(12.0));
            }
            ui.add_space(4.0);
            ui.add_enabled_ui(!busy, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Nudge").color(theme::MUTED));
                    replan |= ui
                        .add(egui::DragValue::new(&mut d.nudge_ms).speed(1.0).range(-5000.0..=5000.0).suffix(" ms"))
                        .on_hover_text("Shift this donor's tracks; positive = later. Try it in the player; verification expects it.")
                        .changed();
                });
            });
            let own = d.seg.is_some();
            let mut seg = d.seg.unwrap_or(app.s.settings.analysis.seg);
            let mut set = None;
            ui.add_enabled_ui(!busy, |ui| {
                if seg_controls(ui, ("seg", i), &mut seg) {
                    set = Some(Some(seg));
                }
                ui.horizontal(|ui| {
                    let note = if app.s.resegmenting() {
                        "updating the segments …"
                    } else if own {
                        "own settings for this donor"
                    } else {
                        "the defaults (Analysis settings)"
                    };
                    ui.label(RichText::new(note).size(12.0).color(theme::FAINT));
                    if own && ui.small_button("Use the defaults").clicked() {
                        set = Some(None);
                    }
                });
            });
            if let Some(v) = set {
                app.set_donor_seg(i, v);
                return;
            }
            let d = &mut app.donors[i];
            let a = d.analysis.as_ref().unwrap();
            if segs > 1 {
                egui::CollapsingHeader::new(RichText::new("Nudge single segments").color(theme::MUTED))
                    .id_salt(("segs", i))
                    .show(ui, |ui| {
                        if d.segment_nudges_ms.len() < segs {
                            d.segment_nudges_ms.resize(segs, 0.0);
                        }
                        egui::Grid::new(("seg-grid", i)).num_columns(4).spacing([10.0, 4.0]).show(ui, |ui| {
                            for (k, sg) in a.segments.iter().enumerate() {
                                ui.label(RichText::new(format!("{}", k + 1)).color(theme::FAINT));
                                ui.label(
                                    RichText::new(format!("{} – {}", hms(sg.start), hms(sg.end)))
                                        .monospace()
                                        .size(12.0),
                                );
                                let off = if sg.drift == 0.0 {
                                    format!("{:+.3} s", sg.offset)
                                } else {
                                    format!("{:+.3} to {:+.3} s", sg.offset, sg.at(sg.end))
                                };
                                ui.label(RichText::new(off).monospace().size(12.0).color(theme::MUTED)).on_hover_text(
                                    if sg.drift == 0.0 {
                                        format!("{} measurements", sg.probes)
                                    } else {
                                        format!("{} measurements; drifts {:+.0} ppm", sg.probes, sg.drift * 1e6)
                                    },
                                );
                                ui.add_enabled_ui(!busy, |ui| {
                                    replan |= ui
                                        .add(
                                            egui::DragValue::new(&mut d.segment_nudges_ms[k])
                                                .speed(1.0)
                                                .range(-5000.0..=5000.0)
                                                .suffix(" ms"),
                                        )
                                        .on_hover_text("On top of the whole-dub nudge; positive = later")
                                        .changed();
                                });
                                ui.end_row();
                            }
                        });
                    });
            }
        });
        ui.add_space(4.0);
    }
    let any_gaps = app.donors.iter().any(|d| d.analysis.as_ref().is_some_and(|a| !a.gaps.is_empty()));
    if any_gaps {
        replan |= ui
            .add_enabled(
                !busy,
                egui::Checkbox::new(&mut app.settings.fill, "Fill stretches without dub with the original audio"),
            )
            .on_hover_text("Off: those stretches stay silent in the new track.")
            .changed();
    }
    if replan {
        app.replan();
    }
    if let Some(Err(e)) = &app.plan {
        ui.label(RichText::new(e).color(theme::BAD));
    }

    let checks = app.checks();
    let several = app.active_donors().len() > 1;
    ui.add_space(6.0);
    if checks.is_empty() {
        ui.label(RichText::new("Nothing to check: every stretch was measured clearly.").color(theme::MUTED));
    } else {
        theme::section(ui, "To check");
        for c in checks {
            let (bg, fg, sub) = if c.warn {
                (theme::WARN_BG, theme::WARN_TEXT, Color32::from_rgb(201, 178, 122))
            } else {
                (theme::RAISED, theme::TEXT_2, theme::MUTED)
            };
            let resp = egui::Frame::new()
                .fill(bg)
                .corner_radius(theme::CARD_RADIUS)
                .inner_margin(10)
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        let (r, _) = ui.allocate_exact_size(vec2(12.0, 16.0), Sense::hover());
                        icon::diamond(ui.painter(), r.center(), 9.0, if c.warn { theme::WARN } else { theme::MUTED });
                        ui.vertical(|ui| {
                            let title =
                                if several { format!("D{}: {}", c.donor + 1, c.title) } else { c.title.clone() };
                            ui.label(RichText::new(title).color(fg));
                            ui.label(RichText::new(&c.detail).color(sub).size(12.0));
                        });
                    });
                })
                .response
                .interact(Sense::click())
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text("Play this spot");
            if resp.clicked() {
                if let (Some(t), Some(p)) = (c.time, &mut app.player) {
                    // Start a little before the spot, so its run-up is heard too.
                    p.seek((t - 10.0).max(0.0));
                    p.play();
                    let d = app.duration();
                    app.view = ((t - 90.0).max(0.0), (t + 90.0).min(d));
                }
            }
        }
    }

    ui.add_space(12.0);
    ui.horizontal(|ui| {
        if ui.add(theme::secondary("Back")).clicked() {
            app.step = Step::Sources;
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.add_enabled(app.plan_ok().is_some() && !busy, theme::primary("Next: output")).clicked() {
                app.step = Step::Output;
            }
        });
    });
}

fn output(ui: &mut egui::Ui, app: &mut App) {
    heading(ui, "Output and verify");
    let busy = app.busy();
    let duration = app.duration();
    let Some(plan) = app.plan_ok().cloned() else {
        ui.label(RichText::new("Analyze first.").color(theme::MUTED));
        return;
    };
    let mut replan = false;

    theme::section(ui, "File");
    // Button first (right to left), then the field takes exactly what is left: no width feedback
    // loop that would widen the panel every frame.
    ui.allocate_ui_with_layout(
        vec2(ui.available_width(), 28.0),
        egui::Layout::right_to_left(egui::Align::Center),
        |ui| {
            if ui.add_enabled(!busy, egui::Button::new("Save as…")).clicked() {
                let mut dlg = rfd::FileDialog::new().add_filter("Matroska", &["mkv"]);
                if let Some(dir) = plan.output.parent() {
                    dlg = dlg.set_directory(dir);
                }
                if let Some(n) = plan.output.file_name() {
                    dlg = dlg.set_file_name(n.to_string_lossy());
                }
                if let Some(p) = dlg.save_file() {
                    app.output = p.display().to_string();
                    replan = true;
                }
            }
            let hint = plan.output.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let mut name = app.output.clone();
            let r = ui.add_enabled_ui(!busy, |ui| {
                ui.add_sized(
                    [ui.available_width(), 26.0],
                    egui::TextEdit::singleline(&mut name)
                        .vertical_align(egui::Align::Center)
                        .hint_text(theme::hint(hint)),
                )
            });
            let r = r.inner;
            if r.changed() {
                app.output = name;
            }
            replan |= r.lost_focus();
        },
    );
    let dir = plan.output.parent().map(|d| d.display().to_string()).unwrap_or_default();
    let next_to = app.target_info().and_then(|t| t.path.parent()).is_some_and(|p| Some(p) == plan.output.parent());
    ui.label(RichText::new(if next_to { format!("{dir} · next to the target") } else { dir }).color(theme::MUTED));
    if plan.output.exists() && app.result.is_none() {
        ui.label(RichText::new("This file exists and will be replaced after a confirmation.").color(theme::WARN_TEXT));
    }

    ui.add_space(8.0);
    theme::section(ui, "Tracks in the output");
    let t = app.target_info().cloned();
    let mut default_pick = app.default_audio;
    let target_default = t.as_ref().and_then(|t| t.audio.iter().find(|a| a.default).map(|a| a.order));
    let effective = match default_pick {
        DefaultPick::Keep => target_default.map(DefaultPick::Target).unwrap_or(DefaultPick::Keep),
        x => x,
    };
    // "default" switch: the audio track players pick first.
    let default_switch = |ui: &mut egui::Ui, on: bool| -> bool {
        let text = RichText::new("default").size(12.0).color(if on { theme::ON_ACCENT } else { theme::MUTED });
        let b = egui::Button::new(text)
            .fill(if on { theme::ACCENT } else { theme::RAISED })
            .corner_radius(10)
            .min_size(vec2(0.0, 22.0));
        ui.add_enabled(!busy, b).on_hover_text("The audio track players start with").clicked() && !on
    };
    let renamed = |kind: Kind, order: usize| plan.target_renames.iter().find(|r| r.kind == kind && r.order == order);
    // Rows in output order; a row's grip drags it to another place among the tracks of its kind.
    let mut rows: Vec<(Kind, egui::Rect)> = Vec::new();
    let mut drag: Option<(Option<usize>, Kind, usize, usize, bool)> = None;
    let grid = egui::Grid::new("out-tracks").num_columns(6).spacing([8.0, 6.0]).show(ui, |ui| {
        for kind in [Kind::Audio, Kind::Subtitle] {
            let order = plan.order(kind);
            for (n, id) in order.iter().enumerate() {
                let k = id.order;
                let donor = match id.source {
                    Source::Target => None,
                    Source::Donor(d) => Some(app.plan_donors[d]),
                };
                let r = drag_grip(ui, order.len() > 1 && !busy);
                rows.push((kind, r.rect));
                if r.dragged() || r.drag_stopped() {
                    drag = Some((donor, kind, k, n, r.drag_stopped()));
                }
                match (id.source, &t) {
                    (Source::Target, Some(t)) => {
                        let (hover, lang0, title0, what) = match kind {
                            Kind::Audio => {
                                let a = &t.audio[k];
                                let what = format!("{} {}", codec_label(&a.codec), channels(a.channels));
                                (audio_text(a, None).0, a.language.clone(), a.title.clone(), what)
                            }
                            Kind::Subtitle => {
                                let st = &t.subtitles[k];
                                (
                                    sub_text(st),
                                    st.language.clone(),
                                    st.title.clone(),
                                    format!("{} subs", codec_label(&st.codec)),
                                )
                            }
                        };
                        ui.label(RichText::new("T").color(theme::MUTED)).on_hover_text(hover);
                        let lang = renamed(kind, k).and_then(|r| r.language.clone()).or(lang0);
                        replan |= names_editor(
                            ui,
                            &mut app.target_names,
                            ("t", 0),
                            kind,
                            k,
                            lang.as_deref(),
                            title0.as_deref(),
                            busy,
                        );
                        ui.label(RichText::new(what).color(theme::MUTED));
                        if kind == Kind::Subtitle {
                            ui.label("");
                        } else if default_switch(ui, effective == DefaultPick::Target(k)) {
                            default_pick = DefaultPick::Target(k);
                        }
                    }
                    (Source::Donor(d), _) => {
                        let i = app.plan_donors[d];
                        let dp = &plan.donors[d];
                        ui.label(RichText::new(format!("D{}", i + 1)).color(theme::donor(i)));
                        let (lang, title) = match kind {
                            Kind::Audio => {
                                dp.audio.iter().find(|a| a.track == k).map(|a| (a.language.clone(), a.title.clone()))
                            }
                            Kind::Subtitle => {
                                dp.subs.iter().find(|s| s.track == k).map(|s| (s.language.clone(), s.title.clone()))
                            }
                        }
                        .unwrap_or_default();
                        replan |= names_editor(
                            ui,
                            &mut app.donors[i].names,
                            ("d", i),
                            kind,
                            k,
                            lang.as_deref(),
                            title.as_deref(),
                            busy,
                        );
                        match dp.audio.iter().find(|a| a.track == k).filter(|_| kind == Kind::Audio) {
                            Some(a) => {
                                let est =
                                    driftless_core::report::approx_size(a.est_bitrate, duration).unwrap_or_default();
                                ui.label(
                                    RichText::new(format!("{} {est}", crate::ui::codec_word(a.codec)).trim_end())
                                        .color(theme::MUTED),
                                )
                                .on_hover_text(&a.codec_reason);
                                if default_switch(ui, effective == DefaultPick::Donor(i, k)) {
                                    default_pick = DefaultPick::Donor(i, k);
                                }
                            }
                            None => {
                                ui.label(RichText::new("subs, retimed").color(theme::MUTED));
                                ui.label("");
                            }
                        }
                    }
                    _ => {}
                }
                ui.end_row();
            }
        }
    });
    if let Some((donor, kind, k, pos, dropped)) = drag {
        // Gap the pointer is over (0 = before the first row of the kind), and the line marking it.
        let same: Vec<egui::Rect> = rows.iter().filter(|r| r.0 == kind).map(|r| r.1).collect();
        if let (Some(y), Some(first), Some(last)) =
            (ui.input(|i| i.pointer.interact_pos()).map(|p| p.y), same.first(), same.last())
        {
            let gap = same.iter().filter(|r| r.center().y < y).count();
            let line_y = match gap {
                0 => first.top() - 3.0,
                g if g == same.len() => last.bottom() + 3.0,
                g => (same[g - 1].bottom() + same[g].top()) / 2.0,
            };
            // Without the dragged row the others close up.
            let to = if gap > pos { gap - 1 } else { gap };
            if dropped {
                // Replans itself; no-op when the track lands where it was.
                app.place_track(donor, kind, k, to);
            } else {
                let x = grid.response.rect.x_range();
                // The dragged row stays tinted; the line shows where it would land.
                if let Some(row) = same.get(pos) {
                    let r = egui::Rect::from_x_y_ranges(x, row.y_range().expand(3.0));
                    ui.painter().rect_filled(r, 4, theme::ACCENT.gamma_multiply(0.12));
                }
                if to != pos {
                    ui.painter().hline(x, line_y, Stroke::new(2.0_f32, theme::ACCENT));
                }
            }
        }
    }
    if default_pick != app.default_audio {
        app.default_audio = default_pick;
        replan = true;
    }

    if !app.codec_choices.is_empty() {
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.label("Audio format").on_hover_text(
                "Format of the added audio. auto: copy the donor's packets when nothing is stretched, spliced or \
                 filled, else FLAC (lossless: 16 bit from lossy dubs, 24 bit from lossless ones; large). AAC, AC3, E-AC3 and Opus are lossy and much smaller.",
            );
            let before = app.settings.codec;
            let current = app.codec_choices.get(app.settings.codec).cloned();
            let text = current.map(|c| format!("{}  {}", c.label, c.size())).unwrap_or_default();
            egui::ComboBox::from_id_salt("codec").selected_text(text.trim_end()).width(220.0).show_ui(ui, |ui| {
                for (k, c) in app.codec_choices.clone().iter().enumerate() {
                    let label = format!("{}  {}", c.label, c.size());
                    ui.add_enabled_ui(c.possible, |ui| {
                        ui.selectable_value(&mut app.s.settings.codec, k, label.trim_end())
                            .on_disabled_hover_text("Only when the dub needs no stretch, splice or fill");
                    });
                }
            });
            replan |= before != app.settings.codec;
        });
    }

    ui.add_space(6.0);
    ui.horizontal_wrapped(|ui| {
        let chip = |ui: &mut egui::Ui, s: String| {
            egui::Frame::new()
                .fill(theme::RAISED)
                .corner_radius(theme::RADIUS)
                .inner_margin(egui::Margin::symmetric(9, 5))
                .show(ui, |ui| {
                    ui.label(RichText::new(s).color(theme::MUTED));
                });
        };
        let muxer = if plan.muxer == driftless_core::plan::Muxer::Mkvmerge { "mkvmerge" } else { "ffmpeg" };
        chip(ui, format!("Muxer: {muxer}"));
        chip(ui, format!("Verify within {:.0} ms", app.settings.threshold_ms));
        if plan.tweaks.strict_interleave && plan.muxer == driftless_core::plan::Muxer::Ffmpeg {
            chip(ui, "Strict interleaving".into());
        }
        if plan.tweaks.drop_chapters {
            chip(ui, "No chapters".into());
        }
        if plan.tweaks.drop_attachments {
            chip(ui, "No attachments".into());
        }
        if ui.link(if app.more_options { "Fewer options" } else { "More options" }).clicked() {
            app.more_options = !app.more_options;
        }
    });
    if app.more_options {
        card(ui, |ui| {
            egui::Grid::new("opts").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
                ui.label("Muxer").on_hover_text("auto: mkvmerge for Matroska targets when installed, else ffmpeg.");
                let before = app.settings.muxer;
                egui::ComboBox::from_id_salt("muxer").selected_text(MUXERS[app.settings.muxer.min(2)]).show_ui(
                    ui,
                    |ui| {
                        for (k, c) in MUXERS.iter().enumerate() {
                            ui.selectable_value(&mut app.settings.muxer, k, *c);
                        }
                    },
                );
                replan |= before != app.settings.muxer;
                ui.end_row();
                ui.label("Verify within").on_hover_text("Passes when 90 % of the measurements are within this.");
                ui.add(egui::DragValue::new(&mut app.settings.threshold_ms).range(5.0..=500.0).suffix(" ms"));
                ui.end_row();
                ui.label("Interleaving");
                let ffmpeg = plan.muxer == driftless_core::plan::Muxer::Ffmpeg;
                replan |= ui
                    .add_enabled(
                        ffmpeg,
                        egui::Checkbox::new(&mut app.settings.strict_interleave, "Strict (-max_interleave_delta 0)"),
                    )
                    .on_hover_text(
                        "Wait for every stream when interleaving: fixes silent audio at stream joins. Applied \
                         automatically when ffmpeg warns that it forced the interleaving. (mkvmerge always interleaves \
                         strictly.)",
                    )
                    .changed();
                ui.end_row();
                ui.label("Clean up");
                ui.vertical(|ui| {
                    replan |= ui.checkbox(&mut app.drop_chapters, "Remove chapters").changed();
                    replan |=
                        ui.checkbox(&mut app.drop_attachments, "Remove attachments (fonts, cover images)").changed();
                });
                ui.end_row();
            });
        });
    }
    if replan {
        app.replan();
    }

    ui.add_space(10.0);
    match (&app.result, app.phase) {
        (_, Phase::Muxing) => progress(ui, app),
        (Some(r), _) => {
            let r = r.clone();
            result_card(ui, app, &r);
            ui.add_space(8.0);
            before_after(ui, app, &plan);
        }
        (None, _) => {
            ui.label(
                RichText::new("The video is copied, not re-encoded. The file is kept only if it verifies.")
                    .color(theme::FAINT)
                    .size(12.0),
            );
            ui.add_space(4.0);
            if ui
                .add_enabled(app.can_mux(), theme::primary("Mux + verify").min_size(vec2(ui.available_width(), 38.0)))
                .clicked()
            {
                app.ask_mux();
            }
        }
    }

    ui.add_space(12.0);
    ui.horizontal(|ui| {
        if ui.add_enabled(!busy, theme::secondary("Back")).clicked() {
            app.step = Step::Analysis;
        }
        if app.result.is_some() {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.add(theme::secondary("Next film")).clicked() {
                    app.reset();
                }
                if let Some(f) = app.result.as_ref().and_then(|r| r.file.clone()) {
                    if ui.add(theme::secondary("Open folder")).clicked() {
                        open_folder(&f);
                    }
                }
            });
        }
    });
}

/// Language (combo box with type-to-filter) and title of one output track, stored in `names`.
/// Returns true when a committed change needs a new plan.
/// The handle a track row is dragged by: two columns of dots, a grab cursor on hover.
fn drag_grip(ui: &mut egui::Ui, enabled: bool) -> egui::Response {
    let sense = if enabled { Sense::drag() } else { Sense::hover() };
    let (rect, r) = ui.allocate_exact_size(vec2(14.0, 24.0), sense);
    let c = if !enabled {
        theme::LINE
    } else if r.dragged() {
        theme::ACCENT
    } else if r.hovered() {
        theme::TEXT
    } else {
        theme::FAINT
    };
    let m = rect.center();
    for dx in [-2.5, 2.5] {
        for dy in [-5.0, 0.0, 5.0] {
            ui.painter().circle_filled(m + vec2(dx, dy), 1.3, c);
        }
    }
    if enabled {
        if r.dragged() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
        } else if r.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
        }
    }
    if enabled { r.on_hover_text("Drag to reorder") } else { r }
}

#[allow(clippy::too_many_arguments)]
fn names_editor(
    ui: &mut egui::Ui,
    names: &mut Vec<(Kind, usize, driftless_core::plan::TrackNames)>,
    salt: (&str, usize),
    kind: Kind,
    track: usize,
    language: Option<&str>,
    title: Option<&str>,
    busy: bool,
) -> bool {
    let pos = match names.iter().position(|n| n.0 == kind && n.1 == track) {
        Some(p) => p,
        None => {
            names.push((kind, track, Default::default()));
            names.len() - 1
        }
    };
    let mut changed = false;
    ui.add_enabled_ui(!busy, |ui| {
        if let Some(code) = lang_combo(ui, (salt, kind as u8, track), language, None) {
            names[pos].2.language = Some(code);
            changed = true;
        }
    });
    ui.add_enabled_ui(!busy, |ui| {
        let mut t = names[pos].2.title.clone().unwrap_or_default();
        let r = ui
            .add_sized(
                [140.0, 24.0],
                egui::TextEdit::singleline(&mut t)
                    .vertical_align(egui::Align::Center)
                    .hint_text(theme::hint(title.unwrap_or("no title"))),
            )
            .on_hover_text("Track title shown by players; empty = keep the current one");
        if r.changed() {
            names[pos].2.title = Some(t);
        }
        changed |= r.lost_focus();
    });
    changed
}

/// Language combo box. The popup starts with a filter field that has the keyboard focus: typing
/// narrows the list (name or code), Enter picks the first match. Returns the chosen ISO 639-2/B
/// code (`und` for undetermined). With `auto`, no language shows that label and the list starts
/// with it (chosen: an empty code).
pub(crate) fn lang_combo(
    ui: &mut egui::Ui,
    salt: impl std::hash::Hash,
    current: Option<&str>,
    auto: Option<&str>,
) -> Option<String> {
    let id = ui.make_persistent_id(("lang-combo", salt));
    let current = current.and_then(lang::normalize);
    let shown = current.map(|l| l.name).or(auto).unwrap_or("Undetermined");
    let mut picked = None;
    ui.set_min_width(128.0);
    let resp = egui::ComboBox::from_id_salt(id).width(124.0).height(320.0).selected_text(shown).show_ui(ui, |ui| {
        let fid = id.with("filter");
        let mut filter: String = ui.data_mut(|d| d.get_temp(fid).unwrap_or_default());
        let r = ui.add(
            egui::TextEdit::singleline(&mut filter)
                .vertical_align(egui::Align::Center)
                .hint_text(theme::hint("type to find"))
                .desired_width(150.0),
        );
        if !r.has_focus() && !r.lost_focus() {
            r.request_focus();
        }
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
        let und_matches = f.is_empty() || "undetermined".starts_with(&f) || f == "und";
        if ui.input(|i| i.key_pressed(egui::Key::Enter)) {
            picked = all.first().map(|l| l.bib.to_string()).or(und_matches.then(|| "und".to_string()));
            ui.close();
        }
        if let Some(a) = auto.filter(|_| f.is_empty()) {
            if ui.selectable_label(current.is_none(), a).clicked() {
                picked = Some(String::new());
            }
        }
        if und_matches && ui.selectable_label(current.is_none() && auto.is_none(), "Undetermined").clicked() {
            picked = Some("und".into());
        }
        for l in all {
            if ui.selectable_label(current.map(|c| c.bib) == Some(l.bib), format!("{}  ({})", l.name, l.bib)).clicked()
            {
                picked = Some(l.bib.to_string());
            }
        }
        ui.data_mut(|d| d.insert_temp(fid, filter));
    });
    // A closed popup starts with an empty filter next time.
    if resp.inner.is_none() {
        ui.data_mut(|d| d.remove::<String>(id.with("filter")));
    }
    picked
}

/// Before and after: the target's tracks and the written file's, added ones marked.
fn before_after(ui: &mut egui::Ui, app: &App, plan: &driftless_core::Plan) {
    let (Some(t), Some(r)) = (app.target_info(), &app.result) else { return };
    let Some(file) = &r.file else { return };
    theme::section(ui, "Before and after");
    let size = |p: &std::path::Path| std::fs::metadata(p).map(|m| m.len() as f64 / 1e9).unwrap_or(0.0);
    let tag = |ui: &mut egui::Ui, text: &str, fg: Color32, bg: Color32| {
        egui::Frame::new().fill(bg).corner_radius(4).inner_margin(egui::Margin::symmetric(6, 1)).show(ui, |ui| {
            ui.label(RichText::new(text).size(11.0).color(fg));
        });
    };
    card(ui, |ui| {
        ui.label(RichText::new(format!("Before · {} · {:.2} GB", t.name(), size(&t.path))).strong());
        ui.label(RichText::new(media_meta(t)).color(theme::MUTED));
        for a in &t.audio {
            ui.horizontal(|ui| {
                let kept = plan.target_audio.contains(&a.order);
                ui.label(RichText::new(audio_text(a, None).0).color(if kept { theme::TEXT_2 } else { theme::FAINT }));
                if !kept {
                    tag(ui, "removed", theme::BAD, theme::BAD_BG);
                }
            });
        }
        for s in &t.subtitles {
            ui.horizontal(|ui| {
                let kept = plan.target_subs.contains(&s.order);
                ui.label(RichText::new(sub_text(s)).color(if kept { theme::TEXT_2 } else { theme::FAINT }));
                if !kept {
                    tag(ui, "removed", theme::BAD, theme::BAD_BG);
                }
            });
        }
    });
    ui.add_space(4.0);
    card(ui, |ui| {
        let name = file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        ui.label(RichText::new(format!("After · {name} · {:.2} GB", size(file))).strong());
        match &app.output_info {
            None => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(RichText::new("reading the new file…").color(theme::MUTED));
                });
            }
            Some(Err(e)) => {
                ui.label(RichText::new(e).color(theme::BAD));
            }
            Some(Ok(o)) => {
                ui.label(RichText::new(media_meta(o)).color(theme::MUTED));
                for a in &o.audio {
                    ui.horizontal(|ui| {
                        let title = a.title.as_deref().map(|t| format!(" \"{t}\"")).unwrap_or_default();
                        ui.label(format!("{}{title}", audio_text(a, None).0));
                        if plan.is_added(Kind::Audio, a.order) {
                            tag(ui, "new", theme::GOOD, theme::GOOD_BG);
                        }
                        if a.default {
                            tag(ui, "default", theme::TEXT_2, theme::RAISED);
                        }
                    });
                }
                for s in &o.subtitles {
                    ui.horizontal(|ui| {
                        ui.label(sub_text(s));
                        if plan.is_added(Kind::Subtitle, s.order) {
                            tag(ui, "new", theme::GOOD, theme::GOOD_BG);
                        }
                    });
                }
            }
        }
    });
}

fn result_card(ui: &mut egui::Ui, app: &mut App, r: &driftless_core::pipeline::MuxResult) {
    let (bg, line, badge, word) = match r.verdict {
        Verdict::Pass => (theme::GOOD_BG, theme::GOOD_LINE, theme::GOOD, "PASS"),
        Verdict::Unverified => (theme::WARN_BG, theme::WARN, theme::WARN, "UNVERIFIED"),
        Verdict::Fail => (theme::BAD_BG, theme::BAD, theme::BAD, "FAIL"),
    };
    egui::Frame::new()
        .fill(bg)
        .stroke(Stroke::new(1.0_f32, line))
        .corner_radius(theme::CARD_RADIUS)
        .inner_margin(12)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            // Wrapped: a long file name (and the unverified note) must not widen the panel.
            ui.horizontal_wrapped(|ui| {
                egui::Frame::new().fill(badge).corner_radius(4).inner_margin(egui::Margin::symmetric(8, 2)).show(
                    ui,
                    |ui| {
                        ui.label(RichText::new(word).strong().color(theme::ON_ACCENT));
                    },
                );
                let name =
                    |f: &std::path::Path| f.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                let what = match (&r.file, r.verdict) {
                    (Some(f), Verdict::Pass) => format!("{} written", name(f)),
                    (Some(f), Verdict::Unverified) => {
                        format!("{} written; the sync could not be measured, check it by ear", name(f))
                    }
                    (Some(f), Verdict::Fail) => format!("kept as {}", f.display()),
                    (None, _) => "nothing written".to_string(),
                };
                ui.add(egui::Label::new(what).wrap());
            });
            for t in &r.verification.tracks {
                let c = match (t.pass, t.measured) {
                    (true, _) => Color32::from_rgb(181, 216, 192),
                    (false, false) => theme::WARN_TEXT,
                    (false, true) => theme::BAD,
                };
                ui.add(
                    egui::Label::new(
                        RichText::new(format!("{}: {}", t.label, t.detail)).monospace().size(12.0).color(c),
                    )
                    .wrap(),
                );
            }
            let failed: Vec<&str> = r.verification.checks.iter().filter(|c| !c.pass).map(|c| c.name.as_str()).collect();
            if failed.is_empty() {
                ui.label(
                    RichText::new("Tracks, tags, duration and interleaving checked.")
                        .color(Color32::from_rgb(143, 179, 155)),
                );
            } else {
                ui.label(RichText::new(format!("Failed: {}", failed.join(", "))).color(theme::BAD));
            }
            for f in &r.mux.fixes {
                ui.add(egui::Label::new(RichText::new(format!("Fixed: {f}")).color(theme::WARN_TEXT)).wrap());
            }
            if !r.mux.warnings.is_empty() {
                egui::CollapsingHeader::new(
                    RichText::new(format!("{} muxer warning(s)", r.mux.warnings.len())).color(theme::WARN_TEXT),
                )
                .id_salt("mux-warnings")
                .show(ui, |ui| {
                    for w in &r.mux.warnings {
                        ui.add(egui::Label::new(RichText::new(w).monospace().size(11.5).color(theme::TEXT_2)).wrap());
                    }
                });
            }
            if ui.link(if app.show_checks { "Hide checks" } else { "Show all checks" }).clicked() {
                app.show_checks = !app.show_checks;
            }
            if app.show_checks {
                for c in &r.verification.checks {
                    ui.horizontal(|ui| {
                        let (rr, _) = ui.allocate_exact_size(vec2(14.0, 14.0), Sense::hover());
                        if c.pass {
                            icon::check(ui.painter(), rr.center(), 14.0, theme::GOOD);
                        } else {
                            icon::cross(ui.painter(), rr, theme::BAD);
                        }
                        ui.label(RichText::new(format!("{}: {}", c.name, c.detail)).size(12.0));
                    });
                }
            }
        });
    let _ = LogKind::Normal;
}

fn open_folder(file: &std::path::Path) {
    driftless_core::tools::reveal(file);
}
