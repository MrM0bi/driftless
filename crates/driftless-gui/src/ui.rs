//! Layout: header with the steps, the step panel on the left, player and timeline on the right,
//! an optional log at the bottom.

use crate::app::{App, LogKind, Mode, Phase, Step};
use crate::player::CompareMode;
use crate::theme::{self, icon};
use driftless_core::Codec;
use driftless_core::report::hms;
use driftless_core::verify::Verdict;
use eframe::egui::{self, Align2, Color32, FontId, Pos2, Rect, RichText, Sense, Stroke, pos2, vec2};

pub fn codec_word(c: Codec) -> &'static str {
    match c {
        Codec::Copy => "copy",
        Codec::Flac => "FLAC",
        Codec::Aac => "AAC",
        Codec::Ac3 => "AC3",
        Codec::Eac3 => "E-AC3",
        Codec::Opus => "Opus",
    }
}

pub fn draw(ctx: &egui::Context, app: &mut App) {
    egui::TopBottomPanel::top("header")
        .exact_height(56.0)
        .frame(
            egui::Frame::new()
                .fill(theme::BAR)
                .inner_margin(egui::Margin::symmetric(16, 0))
                .stroke(Stroke::new(1.0_f32, theme::LINE)),
        )
        .show(ctx, |ui| header(ui, app));
    if app.notices().next().is_some() {
        let required = app.notices().any(|c| c.required);
        egui::TopBottomPanel::top("notices")
            .frame(
                egui::Frame::new()
                    .fill(if required { theme::BAD_BG } else { theme::WARN_BG })
                    .inner_margin(egui::Margin::symmetric(16, 6))
                    .stroke(Stroke::new(1.0_f32, theme::LINE)),
            )
            .show(ctx, |ui| notices(ui, app));
    }
    if app.show_log {
        egui::TopBottomPanel::bottom("log")
            .resizable(true)
            .default_height(170.0)
            .frame(egui::Frame::new().fill(theme::BG).inner_margin(10).stroke(Stroke::new(1.0_f32, theme::LINE)))
            .show(ctx, |ui| {
                cache_row(ui, app);
                log(ui, app);
            });
    }
    let screen = ctx.screen_rect();
    // New ids: sizes remembered from older layouts must not override the new defaults.
    egui::SidePanel::left("steps-v2")
        .default_width((screen.width() * 0.22).clamp(420.0, 560.0))
        .width_range(340.0..=760.0)
        .resizable(true)
        .frame(egui::Frame::new().fill(theme::PANEL).inner_margin(18).stroke(Stroke::new(1.0_f32, theme::LINE)))
        .show(ctx, |ui| {
            // The panel keeps the width the user gave it; content wraps instead of widening it.
            let w = ui.available_width();
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                ui.set_max_width(w);
                match app.mode {
                    Mode::Single => crate::steps::show(ui, app),
                    Mode::Batch => crate::batch::panel(ui, app),
                }
            });
        });
    if app.mode == Mode::Batch {
        // Where single mode has the player and the timeline: the queue.
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(theme::BG).inner_margin(egui::Margin::symmetric(18, 14)))
            .show(ctx, |ui| crate::batch::main(ui, app));
        return;
    }
    let timeline_h = crate::timeline::height(app.active_donors().len());
    egui::TopBottomPanel::bottom("timeline-v2")
        .default_height(timeline_h.max(screen.height() * 0.3))
        // The timeline has priority: it may take all but a strip of player (header, controls, a
        // small picture); the player gives way first when the window shrinks.
        .height_range(timeline_h.min(220.0)..=(screen.height() - 200.0).max(timeline_h))
        .resizable(true)
        .frame(
            egui::Frame::new()
                .fill(theme::BAR)
                .inner_margin(egui::Margin { left: 0, right: 0, top: 8, bottom: 0 })
                .stroke(Stroke::new(1.0_f32, theme::LINE)),
        )
        .show(ctx, |ui| crate::timeline::show(ui, app));
    egui::CentralPanel::default()
        .frame(egui::Frame::new().fill(Color32::from_rgb(13, 15, 18)).inner_margin(14))
        .show(ctx, |ui| player(ui, app));
    if app.confirm_overwrite {
        confirm(ctx, app);
    }
}

fn header(ui: &mut egui::Ui, app: &mut App) {
    ui.horizontal_centered(|ui| {
        brand(ui);
        ui.add_space(16.0);
        mode_switch(ui, app);
        ui.add_space(16.0);
        if app.mode == Mode::Batch {
            status(ui, app);
            log_toggle(ui, app);
            return;
        }
        let reach = [true, app.analyzed() && app.plan.is_some(), app.plan_ok().is_some()];
        for (k, (step, name)) in
            [(Step::Sources, "Sources"), (Step::Analysis, "Analysis"), (Step::Output, "Output and verify")]
                .into_iter()
                .enumerate()
        {
            if k > 0 {
                let (r, _) = ui.allocate_exact_size(vec2(28.0, 2.0), Sense::hover());
                ui.painter().line_segment([r.left_center(), r.right_center()], Stroke::new(1.0_f32, theme::LINE));
            }
            let current = app.step == step;
            let done = app.step > step;
            let enabled = reach[k] && !app.busy();
            let text = RichText::new(name).color(if current { theme::TEXT } else { theme::MUTED });
            let resp = ui
                .add_enabled_ui(enabled || current, |ui| {
                    // The same padding before the badge and after the label, for every step.
                    const PAD: f32 = 10.0;
                    let font = FontId::proportional(13.5);
                    let text_w =
                        ui.painter().layout_no_wrap(text.text().to_string(), font.clone(), theme::TEXT).size().x;
                    let (rect, resp) =
                        ui.allocate_exact_size(vec2(PAD + 22.0 + 8.0 + text_w + PAD, 34.0), Sense::click());
                    let p = ui.painter();
                    if current {
                        p.rect_filled(rect, theme::RADIUS, theme::RAISED);
                    } else if resp.hovered() && enabled {
                        p.rect_filled(rect, theme::RADIUS, Color32::from_rgb(28, 31, 37));
                    }
                    let c = pos2(rect.left() + PAD + 11.0, rect.center().y);
                    if done {
                        p.circle_filled(c, 11.0, Color32::from_rgb(29, 42, 34));
                        icon::check(p, c, 14.0, Color32::from_rgb(143, 220, 171));
                    } else if current {
                        p.circle_filled(c, 11.0, theme::ACCENT);
                        p.text(
                            c,
                            Align2::CENTER_CENTER,
                            (k + 1).to_string(),
                            FontId::proportional(12.0),
                            theme::ON_ACCENT,
                        );
                    } else {
                        p.circle_stroke(c, 10.5, Stroke::new(1.0_f32, theme::LINE));
                        p.text(c, Align2::CENTER_CENTER, (k + 1).to_string(), FontId::proportional(12.0), theme::MUTED);
                    }
                    p.text(
                        pos2(rect.left() + PAD + 22.0 + 8.0, rect.center().y),
                        Align2::LEFT_CENTER,
                        text.text(),
                        font,
                        if current { theme::TEXT } else { theme::MUTED },
                    );
                    resp
                })
                .inner;
            if resp.clicked() && enabled {
                app.step = step;
            }
        }
        ui.add_space(24.0);
        status(ui, app);
        log_toggle(ui, app);
    });
}

fn log_toggle(ui: &mut egui::Ui, app: &mut App) {
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        let log_label = if app.show_log { "Hide log" } else { "Log" };
        if ui.add(egui::Button::new(log_label).frame(false)).clicked() {
            app.show_log = !app.show_log;
        }
    });
}

/// Single film (the three steps) or batch (folders run as a queue): a compact segmented control,
/// the chosen side raised; locked while a job runs.
/// The app icon and the name, as one mark.
fn brand(ui: &mut egui::Ui) {
    let font = FontId::new(18.0, egui::FontFamily::Name(theme::WORDMARK.into()));
    let word = ui.painter().layout_no_wrap("driftless".into(), font, theme::TEXT);
    let (rect, _) = ui.allocate_exact_size(vec2(22.0 + 8.0 + word.size().x, 34.0), Sense::hover());
    let p = ui.painter();
    icon::brand(p, pos2(rect.left() + 11.0, rect.center().y), 22.0);
    p.galley(pos2(rect.left() + 30.0, rect.center().y - word.size().y / 2.0), word, theme::TEXT);
}

fn mode_switch(ui: &mut egui::Ui, app: &mut App) {
    let busy = app.busy();
    let items = [
        (Mode::Single, "Single", "One film: target, donors, analysis, output"),
        (Mode::Batch, "Batch", "Whole folders paired by episode or title and run as a queue"),
    ];
    let font = FontId::proportional(13.0);
    let widths: Vec<f32> = items
        .iter()
        .map(|(_, n, _)| ui.painter().layout_no_wrap(n.to_string(), font.clone(), theme::TEXT).size().x + 24.0)
        .collect();
    let (rect, _) = ui.allocate_exact_size(vec2(widths.iter().sum::<f32>() + 4.0, 28.0), Sense::hover());
    let p = ui.painter();
    p.rect(rect, theme::RADIUS, theme::BG, Stroke::new(1.0_f32, theme::LINE), egui::StrokeKind::Inside);
    let mut x = rect.left() + 2.0;
    for ((mode, name, tip), w) in items.into_iter().zip(widths) {
        let seg = Rect::from_min_size(pos2(x, rect.top() + 2.0), vec2(w, rect.height() - 4.0));
        x += w;
        let on = app.mode == mode;
        let id = ui.id().with(("mode", name));
        let resp = ui.interact(seg, id, if busy && !on { Sense::hover() } else { Sense::click() }).on_hover_text(tip);
        let p = ui.painter();
        if on {
            p.rect_filled(seg, theme::RADIUS - 2, theme::RAISED);
        } else if resp.hovered() && !busy {
            p.rect_filled(seg, theme::RADIUS - 2, theme::PANEL);
        }
        let c = if on {
            theme::TEXT
        } else if busy {
            theme::FAINT
        } else {
            theme::MUTED
        };
        p.text(seg.center(), Align2::CENTER_CENTER, name, font.clone(), c);
        if resp.clicked() {
            app.mode = mode;
        }
    }
}

fn mmss(d: std::time::Duration) -> String {
    let s = d.as_secs();
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

/// Header status: progress with stage, percent and elapsed time while working; otherwise a short
/// summary of where things stand.
fn status(ui: &mut egui::Ui, app: &App) {
    if app.busy() {
        let what = match app.phase {
            Phase::Analyzing => "Analyzing",
            Phase::Batch => "Running the queue",
            _ => "Muxing and verifying",
        };
        let elapsed = app.job_start.map(|t| mmss(t.elapsed())).unwrap_or_default();
        ui.label(RichText::new(what).color(theme::TEXT));
        ui.add(
            egui::ProgressBar::new(app.fraction.clamp(0.0, 1.0) as f32)
                .desired_width(220.0)
                .desired_height(8.0)
                .fill(theme::ACCENT),
        );
        ui.label(RichText::new(format!("{:.0} %", app.fraction * 100.0)).monospace().color(theme::TEXT_2));
        ui.label(RichText::new(&app.stage).color(theme::MUTED));
        ui.label(RichText::new(elapsed).monospace().color(theme::FAINT));
        return;
    }
    let mut parts: Vec<(String, Color32)> = Vec::new();
    if app.mode == Mode::Batch {
        let (waiting, done) = app.folders.counts();
        if waiting + done > 0 {
            let n = waiting + done;
            parts.push((format!("{n} pair{} · {done} done", if n == 1 { "" } else { "s" }), theme::MUTED));
        }
    } else if let Some(r) = &app.result {
        let medians: Vec<String> = r
            .verification
            .tracks
            .iter()
            .map(|t| if t.measured { format!("{:.1} ms", t.stats.median_abs_ms) } else { "not measurable".into() })
            .collect();
        let c = match r.verdict {
            Verdict::Pass => theme::GOOD,
            Verdict::Unverified => theme::WARN,
            Verdict::Fail => theme::BAD,
        };
        parts.push((r.verdict.word().to_string(), c));
        if !medians.is_empty() {
            parts.push((format!("median {}", medians.join(" / ")), theme::TEXT_2));
        }
    } else if app.analyzed() {
        for &i in &app.active_donors() {
            if let Some(a) = &app.donors[i].analysis {
                let segs =
                    if a.segments.len() > 1 { format!("{} segments", a.segments.len()) } else { "one offset".into() };
                parts.push((
                    format!(
                        "D{}: speed {}, {segs}",
                        i + 1,
                        a.speed.exact.map(|r| r.to_string()).unwrap_or(format!("{:.5}", a.speed.factor))
                    ),
                    theme::TEXT_2,
                ));
            }
        }
        let warn = app.checks().iter().filter(|c| c.warn).count();
        if warn > 0 {
            parts.push((format!("{warn} spot{} to check", if warn == 1 { "" } else { "s" }), theme::WARN_TEXT));
        }
    } else if let Some(t) = &app.target {
        let n = app.donors.len();
        parts.push((
            if n == 0 { t.name() } else { format!("{} + {n} donor{}", t.name(), if n == 1 { "" } else { "s" }) },
            theme::MUTED,
        ));
    }
    if let Some((what, d)) = &app.last_job {
        parts.push((format!("{what} took {}", mmss(*d)), theme::FAINT));
    }
    for (k, (text, c)) in parts.into_iter().enumerate() {
        if k > 0 {
            ui.label(RichText::new("·").color(theme::FAINT));
        }
        ui.label(RichText::new(text).color(c));
    }
}

fn player(ui: &mut egui::Ui, app: &mut App) {
    let Some(pl) = &app.player else {
        let msg = app.tools.as_ref().err().cloned().unwrap_or_default();
        ui.centered_and_justified(|ui| ui.label(RichText::new(msg).color(theme::BAD)));
        return;
    };
    let checks = app.checks();
    let controls_h = 52.0;
    let avail = ui.available_size();
    let pic_h = (avail.y - controls_h).max(80.0);
    // Picture, letterboxed in black.
    let (rect, resp) = ui.allocate_exact_size(vec2(avail.x, pic_h), Sense::click());
    let p = ui.painter_at(rect);
    p.rect_filled(rect, 4.0, theme::PICTURE_BG);
    let [w, h] = pl.size;
    let aspect = w as f32 / h.max(1) as f32;
    let (pw, ph) = if rect.width() / rect.height() > aspect {
        (rect.height() * aspect, rect.height())
    } else {
        (rect.width(), rect.width() / aspect)
    };
    let pic = egui::Rect::from_center_size(rect.center(), vec2(pw, ph));
    let full_uv = egui::Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
    let mode = pl.compare_mode;
    let mut new_split = None;
    match pl.texture() {
        Some(tex) if mode != CompareMode::Off => {
            // Target on one side of the split, the donor (placed by the plan) on the other, each
            // fitted into the same picture area.
            let vertical = mode == CompareMode::Vertical;
            let split =
                if vertical { pic.left() + pic.width() * pl.split } else { pic.top() + pic.height() * pl.split };
            let (a_clip, b_clip) = if vertical {
                (
                    egui::Rect::from_min_max(pic.min, pos2(split, pic.bottom())),
                    egui::Rect::from_min_max(pos2(split, pic.top()), pic.max),
                )
            } else {
                (
                    egui::Rect::from_min_max(pic.min, pos2(pic.right(), split)),
                    egui::Rect::from_min_max(pos2(pic.left(), split), pic.max),
                )
            };
            let _ = tex;
            // Each side: its source's picture, fitted into the same picture area.
            for (k, clip) in [a_clip, b_clip].into_iter().enumerate() {
                match pl.side_texture(k) {
                    Some(t) => {
                        let [sw, sh] = pl.side_size(k);
                        let sa = sw as f32 / sh.max(1) as f32;
                        let (bw, bh) = if pic.width() / pic.height() > sa {
                            (pic.height() * sa, pic.height())
                        } else {
                            (pic.width(), pic.width() / sa)
                        };
                        let r = egui::Rect::from_center_size(pic.center(), vec2(bw, bh));
                        p.with_clip_rect(clip).image(t.id(), r, full_uv, Color32::WHITE);
                    }
                    None => {
                        p.with_clip_rect(clip).text(
                            clip.center(),
                            Align2::CENTER_CENTER,
                            "loading the picture…",
                            FontId::proportional(12.0),
                            theme::FAINT,
                        );
                    }
                }
            }
            // The split line with a round grip; drag it.
            let (line_a, line_b) = if vertical {
                (pos2(split, pic.top()), pos2(split, pic.bottom()))
            } else {
                (pos2(pic.left(), split), pos2(pic.right(), split))
            };
            p.line_segment([line_a, line_b], Stroke::new(2.0_f32, Color32::from_white_alpha(220)));
            let knob = egui::Rect::from_center_size(line_a.lerp(line_b, 0.5), vec2(22.0, 22.0));
            p.circle(knob.center(), 11.0, Color32::from_black_alpha(190), Stroke::new(1.5_f32, Color32::WHITE));
            let handle = if vertical {
                egui::Rect::from_min_max(pos2(split - 8.0, pic.top()), pos2(split + 8.0, pic.bottom()))
            } else {
                egui::Rect::from_min_max(pos2(pic.left(), split - 8.0), pos2(pic.right(), split + 8.0))
            };
            let h = ui.interact(handle, ui.id().with("compare-split"), Sense::drag());
            if h.hovered() || h.dragged() {
                ui.ctx().set_cursor_icon(if vertical {
                    egui::CursorIcon::ResizeHorizontal
                } else {
                    egui::CursorIcon::ResizeVertical
                });
            }
            if let Some(ptr) = h.interact_pointer_pos().filter(|_| h.dragged()) {
                let f = if vertical { (ptr.x - pic.left()) / pic.width() } else { (ptr.y - pic.top()) / pic.height() };
                new_split = Some(f.clamp(0.02, 0.98));
            }
            // Which side is which.
            let names = app.compare_pair().map(|k| if k == 0 { "Target".to_string() } else { format!("D{k}") });
            let tag = |at: Pos2, text: &str, right: bool| {
                let g = p.layout_no_wrap(text.to_string(), FontId::proportional(12.0), theme::TEXT);
                let x = if right { at.x - g.size().x - 14.0 } else { at.x };
                let r = egui::Rect::from_min_size(pos2(x, at.y), g.size() + vec2(14.0, 6.0));
                p.rect_filled(r, 4.0, Color32::from_black_alpha(160));
                p.galley(r.min + vec2(7.0, 3.0), g, theme::TEXT);
            };
            if vertical {
                tag(pos2(split - 10.0, pic.bottom() - 34.0), &names[0], true);
                tag(pos2(split + 10.0, pic.bottom() - 34.0), &names[1], false);
            } else {
                tag(pos2(pic.right() - 10.0, split - 34.0), &names[0], true);
                tag(pos2(pic.right() - 10.0, split + 10.0), &names[1], true);
            }
        }
        Some(tex) => {
            p.image(tex.id(), pic, full_uv, Color32::WHITE);
        }
        None => {
            let msg = if app.target.is_none() { "The target's picture appears here" } else { "loading the picture…" };
            p.text(rect.center(), Align2::CENTER_CENTER, msg, FontId::proportional(13.0), theme::FAINT);
        }
    }
    if app.target_info().is_some() {
        let g = p.layout_no_wrap(hms(pl.position), FontId::monospace(12.0), theme::TEXT);
        let r = egui::Rect::from_min_size(pos2(pic.left() + 10.0, pic.top() + 10.0), g.size() + vec2(14.0, 6.0));
        p.rect_filled(r, 4.0, Color32::from_black_alpha(160));
        p.galley(r.min + vec2(7.0, 3.0), g, theme::TEXT);
        // What is playing: the A/B side heard right now, and the loop.
        let x = r.right() + 6.0;
        let chip = |x: f32, text: String, color: Color32| -> f32 {
            let g = p.layout_no_wrap(text, FontId::proportional(12.0), color);
            let r = egui::Rect::from_min_size(pos2(x, pic.top() + 10.0), g.size() + vec2(14.0, 6.0));
            p.rect_filled(r, 4.0, Color32::from_black_alpha(160));
            p.rect_stroke(r, 4.0, Stroke::new(1.0_f32, color.gamma_multiply(0.6)), egui::StrokeKind::Inside);
            p.galley(r.min + vec2(7.0, 3.0), g, color);
            r.right() + 6.0
        };
        if let Some((a, b)) = pl.loop_range() {
            chip(x, format!("Loop {} – {}", hms(a), hms(b)), Color32::from_rgb(156, 195, 255));
        }
        if let Some(c) = checks.iter().find(|c| c.time.is_some_and(|t| (t - pl.position).abs() < 15.0) && c.warn) {
            let g = p.layout_no_wrap(format!("check: {}", c.title), FontId::proportional(12.0), theme::WARN_TEXT);
            let r = egui::Rect::from_min_size(
                pos2(pic.right() - g.size().x - 34.0, pic.top() + 10.0),
                g.size() + vec2(24.0, 6.0),
            );
            p.rect_filled(r, 4.0, Color32::from_black_alpha(170));
            icon::diamond(&p, pos2(r.left() + 9.0, r.center().y), 8.0, theme::WARN);
            p.galley(r.min + vec2(18.0, 3.0), g, theme::WARN_TEXT);
        }
    }
    if let Some(e) = &pl.error {
        p.text(
            pos2(pic.left() + 10.0, pic.bottom() - 16.0),
            Align2::LEFT_CENTER,
            e,
            FontId::proportional(12.0),
            theme::BAD,
        );
    }
    let toggle_key =
        resp.clicked() || ui.input(|i| i.key_pressed(egui::Key::Space)) && !ui.ctx().wants_keyboard_input();
    ui.add_space(8.0);

    let ready = app.target_info().is_some();
    let marks: Vec<f64> = checks.iter().filter_map(|c| c.time).collect();
    let hearing = app.player.as_ref().map(|p| p.hearing()).unwrap_or(0);
    let (pos, playing, listen, labels, n_orig) = {
        let pl = app.player.as_ref().unwrap();
        let spec = pl.spec();
        (
            pl.position,
            pl.playing(),
            pl.listen,
            spec.map(|s| s.labels()).unwrap_or_default(),
            spec.map(|s| s.originals.len()).unwrap_or(0),
        )
    };
    let mut seek = None;
    let mut toggle = toggle_key && ready;
    let mut new_listen = None;
    // The donor and segment the nudge applies to: the dub being heard (else the first dub).
    let dub_track = if listen.track >= n_orig { listen.track } else { n_orig };
    let dub = app.player.as_ref().and_then(|p| p.spec()).and_then(|s| s.dub(dub_track)).map(|d| d.label.clone());
    let donor =
        dub.as_deref().and_then(|l| l.rsplit("· D").next()).and_then(|d| d.parse::<usize>().ok()).map(|n| n - 1);
    let segment = donor.and_then(|i| {
        let a = app.donors.get(i)?.analysis.as_ref()?;
        if a.segments.len() < 2 {
            return None;
        }
        Some(a.segments.iter().rposition(|s| s.start <= pos).unwrap_or(0))
    });
    let mut nudge_changed = false;

    ui.horizontal(|ui| {
        // As tall as the play button: a smaller row grows only once that button is placed, after
        // the first button was already centred on the smaller height.
        ui.set_height(40.0);
        // Left: transport.
        // One row, everything on the same centre line (no nested enabled scopes: they break the
        // row's vertical centring).
        ui.horizontal_centered(|ui| {
            if theme::round_button(ui, 34.0, None, ready, "Previous spot to check", |p, r, c| icon::mark_step(p, r, c, -1.0))
                .clicked()
            {
                seek = marks.iter().rev().find(|t| **t < pos - 1.0).copied().or(Some(0.0));
            }
            let tip = if playing { "Pause (Space)" } else { "Play (Space)" };
            if theme::round_button(ui, 40.0, Some(theme::ACCENT), ready, tip, |p, r, c| {
                if playing { icon::pause_round(p, r, c) } else { icon::play_round(p, r, c) }
            })
            .clicked()
            {
                toggle = true;
            }
            if theme::round_button(ui, 34.0, None, ready, "Next spot to check", |p, r, c| icon::mark_step(p, r, c, 1.0))
                .clicked()
            {
                seek = marks.iter().find(|t| **t > pos + 1.0).copied();
            }
            ui.add_space(4.0);
            ui.label(RichText::new(format!("{} / {}", hms(pos), hms(app.duration()))).monospace().color(theme::TEXT_2))
                .on_hover_text("Left/Right arrow jump 5 s · , . one frame · Space play/pause");
            ui.add_space(4.0);
            let sources = app.compare_sources();
            let pair = app.compare_pair();
            let mut pick = None;
            if let Some(pl) = &mut app.player {
                if theme::pill_toggle(ui, pl.looping, true, "±5 s", "Loop the 10 s around the playhead; it stays there until you turn it off", |p, c, col| {
                    icon::loop_arrow(p, c, 16.0, col)
                })
                .clicked()
                {
                    pl.set_looping(!pl.looping);
                }
                let can = sources.len() > 1;
                let (label, next) = match pl.compare_mode {
                    CompareMode::Off => ("Compare", CompareMode::Vertical),
                    CompareMode::Vertical => ("Side by side", CompareMode::Horizontal),
                    CompareMode::Horizontal => ("Above / below", CompareMode::Off),
                };
                let vertical = pl.compare_mode != CompareMode::Horizontal;
                if theme::pill_toggle(
                    ui,
                    pl.compare_mode != CompareMode::Off,
                    can,
                    label,
                    "Two pictures in one, split; drag the line. Click again to change the split, a third time to turn it off.",
                    |p, c, col| icon::split(p, c, 16.0, col, vertical),
                )
                .clicked()
                {
                    pl.set_compare_mode(next);
                }
                // With more than one donor picture: choose the two sides.
                if pl.compare_mode != CompareMode::Off && sources.len() > 2 {
                    let name = |k: usize| sources.iter().find(|s| s.0 == k).map(|s| s.1.clone()).unwrap_or_default();
                    for side in 0..2 {
                        if side == 1 {
                            ui.label(RichText::new("vs").color(theme::FAINT));
                        }
                        egui::ComboBox::from_id_salt(("compare-side", side)).width(72.0).selected_text(name(pair[side])).show_ui(ui, |ui| {
                            for (k, n) in &sources {
                                if ui.selectable_label(pair[side] == *k, n).clicked() {
                                    let mut p2 = pair;
                                    p2[side] = *k;
                                    pick = Some(p2);
                                }
                            }
                        });
                    }
                }
            }
            if let Some(p2) = pick {
                app.compare_pick = Some(p2);
            }
        });
        // Right: tracks in output order, then A/B apart.
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            // The full row height, so the pills centre on the same line as the transport (a plain
            // `horizontal` is only as tall as a default widget and centres within that).
            let full = vec2(ui.available_width(), ui.available_height());
            ui.allocate_ui_with_layout(full, egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let ab_on = listen.alternate;
                // Same pill frame and height as the track switcher, so both share one baseline.
                let enabled = labels.len() > 1;
                theme::pill_frame().show(ui, |ui| {
                    let ab = egui::Button::new(RichText::new("A/B every 2 s").color(if ab_on {
                        theme::ON_ACCENT
                    } else {
                        theme::TEXT_2
                    }))
                    .fill(if ab_on { theme::ACCENT } else { Color32::TRANSPARENT })
                    .stroke(Stroke::NONE)
                    .corner_radius(13)
                    .min_size(vec2(0.0, 26.0));
                    if ui
                        .add_enabled(enabled, ab)
                        .on_hover_text("Alternate between the track you hear and the original (or the first dub)")
                        .clicked()
                    {
                        new_listen = Some(crate::player::Listen { track: listen.track, alternate: !ab_on });
                    }
                });
                ui.add_space(10.0);
                segmented(ui, &labels, listen.track, hearing, n_orig, |k| {
                    new_listen = Some(crate::player::Listen { track: k, alternate: listen.alternate });
                });
            });
            // Centre: nudge of the dub's donor (whole dub or the segment under the playhead).
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                // The real gap between the transport and the tracks (the item spacing keeps it clear
                // of both).
                let room = ui.available_width();
                // Three widths (as drawn): label + scope + steppers, the scope without the label,
                // steppers only.
                // Below that the nudge lives in the analysis panel alone.
                let (want, label, scope_w) = match room {
                    r if r >= 346.0 => (346.0, true, 100.0),
                    r if r >= 250.0 => (250.0, false, 78.0),
                    r if r >= 162.0 => (162.0, false, 0.0),
                    _ => return,
                };
                ui.add_space(((room - want) / 2.0).max(0.0));
                let Some(i) = donor.filter(|i| *i < app.donors.len()) else {
                    if label {
                        ui.label(RichText::new("Nudge appears with a dub").color(theme::FAINT));
                    }
                    return;
                };
                let busy = app.busy();
                ui.add_enabled_ui(!busy, |ui| {
                    if label {
                        ui.label(RichText::new(format!("Nudge D{}", i + 1)).color(theme::MUTED));
                    }
                    let scope = if app.nudge_segment { segment.map(|k| format!("segment {}", k + 1)) } else { None };
                    if scope_w > 0.0 {
                        let short = |s: String| if label { s } else { s.replace("segment ", "seg. ").replace("whole dub", "whole") };
                        egui::ComboBox::from_id_salt("nudge-scope")
                            .width(scope_w)
                            .selected_text(short(scope.clone().unwrap_or_else(|| "whole dub".into())))
                            .show_ui(ui, |ui| {
                                ui.selectable_value(&mut app.nudge_segment, false, "whole dub");
                                ui.add_enabled_ui(segment.is_some(), |ui| {
                                    ui.selectable_value(&mut app.nudge_segment, true, "segment at playhead");
                                });
                            })
                            .response
                            .on_hover_text(format!("Nudge D{}: the whole dub or the segment at the playhead", i + 1));
                    }
                    let d = &mut app.s.donors[i];
                    let value: &mut f64 = match (app.nudge_segment, segment) {
                        (true, Some(k)) => {
                            if d.segment_nudges_ms.len() <= k {
                                d.segment_nudges_ms.resize(k + 1, 0.0);
                            }
                            &mut d.segment_nudges_ms[k]
                        }
                        _ => &mut d.nudge_ms,
                    };
                    let step_w = if scope_w > 0.0 { 40.0 } else { 34.0 };
                    let step = |t: &str| egui::Button::new(RichText::new(t).size(13.5)).min_size(vec2(step_w, 30.0));
                    if ui.add(step("−10")).on_hover_text("10 ms earlier").clicked() {
                        *value -= 10.0;
                        nudge_changed = true;
                    }
                    nudge_changed |= ui
                        .add(egui::DragValue::new(value).speed(1.0).range(-5000.0..=5000.0).suffix(" ms"))
                        .on_hover_text("Positive = later. Verification expects it.")
                        .drag_stopped();
                    if ui.add(step("+10")).on_hover_text("10 ms later").clicked() {
                        *value += 10.0;
                        nudge_changed = true;
                    }
                });
            });
        });
    });
    if nudge_changed {
        app.replan();
    }
    let pl = app.player.as_mut().unwrap();
    if let Some(f) = new_split {
        pl.split = f;
    }
    // Keys: ← → jump 5 s, , . one frame (when no text field has the keyboard).
    if ready && !ui.ctx().wants_keyboard_input() {
        let (left, right, back, fwd) = ui.input(|i| {
            (
                i.key_pressed(egui::Key::ArrowLeft),
                i.key_pressed(egui::Key::ArrowRight),
                i.key_pressed(egui::Key::Comma),
                i.key_pressed(egui::Key::Period),
            )
        });
        if left {
            pl.skip(-5.0);
        }
        if right {
            pl.skip(5.0);
        }
        if back {
            pl.step_frame(-1);
        }
        if fwd {
            pl.step_frame(1);
        }
    }
    if let Some(l) = new_listen {
        pl.set_listen(l);
    }
    if let Some(t) = seek {
        pl.seek(t);
    }
    if toggle {
        pl.toggle();
    }
}

/// Rounded segmented control: target tracks, a divider, then the added tracks. The track heard
/// right now is filled; while A/B alternates, the fill follows the side being heard and the track
/// you picked keeps an outline.
fn segmented(
    ui: &mut egui::Ui,
    labels: &[String],
    current: usize,
    hearing: usize,
    n_orig: usize,
    mut pick: impl FnMut(usize),
) {
    // Built right to left (the caller's layout), so walk the labels backwards.
    theme::pill_frame().show(ui, |ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        for k in (0..labels.len()).rev() {
            let heard = k == hearing;
            let picked_only = k == current && !heard;
            let b = egui::Button::new(RichText::new(&labels[k]).color(if heard {
                theme::ON_ACCENT
            } else {
                theme::TEXT_2
            }))
            .fill(if heard { theme::ACCENT } else { Color32::TRANSPARENT })
            .stroke(if picked_only { Stroke::new(1.0_f32, theme::ACCENT) } else { Stroke::NONE })
            .corner_radius(13)
            .min_size(vec2(0.0, 26.0));
            let hint = if k < n_orig { "Target track (as it is)" } else { "Added track, as it will be muxed" };
            if ui.add(b).on_hover_text(hint).clicked() {
                pick(k);
            }
            if k == n_orig && n_orig > 0 {
                let (r, _) = ui.allocate_exact_size(vec2(9.0, 20.0), Sense::hover());
                ui.painter().line_segment([r.center_top(), r.center_bottom()], Stroke::new(1.0_f32, theme::LINE));
            }
        }
    });
}

/// Missing tools from the installation check, one line each with where to get it; optional ones
/// can be hidden for good.
fn notices(ui: &mut egui::Ui, app: &mut App) {
    let mut hide = None;
    for c in app.notices() {
        ui.horizontal_wrapped(|ui| {
            let (word, col, text) = if c.required {
                ("Missing", theme::BAD, theme::BAD)
            } else {
                ("Optional", theme::WARN, theme::WARN_TEXT)
            };
            ui.label(RichText::new(word).strong().color(col));
            ui.label(RichText::new(&c.name).strong().color(theme::TEXT));
            ui.label(RichText::new(&c.detail).color(text));
            if let Some(u) = &c.url {
                ui.hyperlink_to("Get it", u).on_hover_text(u);
            }
            if !c.required && ui.small_button("Hide").on_hover_text("Don't show this again").clicked() {
                hide = Some(c.name.clone());
            }
        });
    }
    if let Some(n) = hide {
        app.hide_check(&n);
    }
}

/// The envelope cache's size and a button to empty it, above the log.
fn cache_row(ui: &mut egui::Ui, app: &mut App) {
    let Some(bytes) = app.cache_size else { return };
    ui.horizontal(|ui| {
        let text = format!("Envelope cache: {}", driftless_core::report::size(bytes));
        ui.label(RichText::new(text).size(12.0).color(theme::MUTED)).on_hover_text(
            "Decoded audio levels the analysis reuses. Entries unused for 7 days are deleted \
             automatically, and the cache is kept under 2 GB.",
        );
        let clear = ui.add_enabled(!app.busy() && bytes > 0, egui::Button::new("Clear cache").small());
        if clear.clicked() {
            app.clear_cache();
        }
    });
    ui.add_space(4.0);
}

fn log(ui: &mut egui::Ui, app: &App) {
    egui::ScrollArea::vertical().stick_to_bottom(true).auto_shrink([false, false]).show(ui, |ui| {
        for (k, l) in &app.log {
            let t = RichText::new(l).monospace().size(12.0);
            ui.label(match k {
                LogKind::Normal => t,
                LogKind::Dim => t.color(theme::FAINT),
                LogKind::Good => t.color(theme::GOOD),
                LogKind::Warn => t.color(theme::WARN_TEXT),
                LogKind::Bad => t.color(theme::BAD),
            });
        }
    });
}

fn confirm(ctx: &egui::Context, app: &mut App) {
    let out = app.plan_ok().map(|p| p.output.display().to_string()).unwrap_or_default();
    let mut choice = None;
    egui::Modal::new(egui::Id::new("overwrite")).show(ctx, |ui| {
        ui.set_width(460.0);
        ui.label(RichText::new("Replace the existing file?").size(17.0).strong());
        ui.add_space(4.0);
        ui.label(RichText::new(out).color(theme::MUTED));
        ui.label("It is replaced only after the new file verifies.");
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            if ui.add(theme::primary("Replace")).clicked() {
                choice = Some(true);
            }
            if ui.add(theme::secondary("Cancel")).clicked() {
                choice = Some(false);
            }
        });
    });
    match choice {
        Some(true) => app.start_mux(true),
        Some(false) => app.confirm_overwrite = false,
        None => {}
    }
    let _ = Phase::Idle;
}
