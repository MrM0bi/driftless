//! The film's timeline: ruler with the spots to check, picture thumbnails, the target's audio
//! level, one lane per donor (where its dub plays, where the original audio fills in), and the
//! measurement lane (offsets per probe and the planned levels; after a mux the verification).
//! Click to move the playhead, drag to pan, scroll to zoom.

use crate::app::App;
use crate::theme::{self, icon};
use driftless_core::analyze::GapKind;
use driftless_core::report::hms;
use eframe::egui::{self, Align2, Color32, FontId, Pos2, Rect, Sense, Stroke, pos2, vec2};

const LABEL_W: f32 = 176.0;
const RULER_H: f32 = 22.0;
const PICTURE_H: f32 = 38.0;
const AUDIO_H: f32 = 34.0;
const DONOR_H: f32 = 40.0;
const OFFSET_H: f32 = 84.0;

/// Height the timeline needs for `donors` donor lanes (header included).
pub fn height(donors: usize) -> f32 {
    40.0 + RULER_H + PICTURE_H + AUDIO_H + DONOR_H * donors.max(1) as f32 + OFFSET_H + 8.0
}

struct Map {
    x0: f32,
    w: f32,
    t0: f64,
    t1: f64,
}

impl Map {
    fn x(&self, t: f64) -> f32 {
        self.x0 + ((t - self.t0) / (self.t1 - self.t0).max(1e-9)) as f32 * self.w
    }
    fn t(&self, x: f32) -> f64 {
        self.t0 + ((x - self.x0) / self.w.max(1.0)) as f64 * (self.t1 - self.t0)
    }
}

fn tick_step(span: f64, px: f32) -> f64 {
    let want = span / (px as f64 / 90.0).max(1.0);
    [1.0, 2.0, 5.0, 10.0, 15.0, 30.0, 60.0, 120.0, 300.0, 600.0, 900.0, 1200.0, 1800.0, 3600.0]
        .into_iter()
        .find(|s| *s >= want)
        .unwrap_or(3600.0)
}

fn label_hm(t: f64, step: f64) -> String {
    let s = t.round() as i64;
    if step >= 60.0 { format!("{}:{:02}", s / 3600, s / 60 % 60) } else { hms(t) }
}

pub fn show(ui: &mut egui::Ui, app: &mut App) {
    let dur = app.duration();
    let lanes: Vec<usize> = app.active_donors();
    // Header: title, timecode, legend, view buttons.
    ui.horizontal(|ui| {
        ui.add_space(8.0);
        theme::section(ui, "Timeline");
        let pos = app.player.as_ref().map(|p| p.position).unwrap_or(0.0);
        ui.label(egui::RichText::new(format!("{} / {}", hms(pos), hms(dur))).monospace().color(theme::TEXT_2));
        ui.add_space(12.0);
        legend(ui);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.add_space(8.0);
            if ui.add_enabled(dur > 0.0, egui::Button::new("Whole film")).clicked() {
                app.view = (0.0, dur);
            }
            if ui.add_enabled(dur > 0.0, egui::Button::new("Zoom to playhead")).clicked() {
                let p = app.player.as_ref().map(|p| p.position).unwrap_or(0.0);
                app.view = ((p - 60.0).max(0.0), (p + 60.0).min(dur));
            }
            if lanes.len() > 1 {
                egui::ComboBox::from_id_salt("focus")
                    .selected_text(format!("Offsets of D{}", app.focus_donor + 1))
                    .show_ui(ui, |ui| {
                        for &i in &lanes {
                            ui.selectable_value(
                                &mut app.focus_donor,
                                i,
                                format!("D{} {}", i + 1, app.donors[i].src.name()),
                            );
                        }
                    });
            }
        });
    });
    ui.add_space(4.0);

    let avail = ui.available_size();
    let (rect, resp) = ui.allocate_exact_size(vec2(avail.x, avail.y.max(160.0)), Sense::click_and_drag());
    let p = ui.painter_at(rect);
    p.rect_filled(rect, 0.0, theme::BAR);
    if dur <= 0.0 {
        p.text(
            rect.center(),
            Align2::CENTER_CENTER,
            "Choose a target to see its timeline",
            FontId::proportional(13.0),
            theme::FAINT,
        );
        return;
    }
    if app.view.1 <= app.view.0 {
        app.view = (0.0, dur);
    }
    let lanes_rect = Rect::from_min_max(pos2(rect.left() + LABEL_W, rect.top()), rect.max);
    // A taller panel grows the drift viewer; the separator above it moves height to the audio and
    // donor lanes (the picture lane keeps its size).
    let n_lanes = lanes.len().max(1);
    let base = RULER_H + PICTURE_H + AUDIO_H + DONOR_H * n_lanes as f32 + OFFSET_H;
    let extra = (rect.height() - base).max(0.0);
    app.tracks_extra = app.tracks_extra.clamp(0.0, extra);
    let per = app.tracks_extra / (1 + n_lanes) as f32;
    let (pic_h, aud_h, donor_h) = (PICTURE_H, AUDIO_H + per, DONOR_H + per);
    let sep_y = rect.top() + RULER_H + pic_h + aud_h + donor_h * n_lanes as f32;
    let off_h = rect.bottom() - sep_y;
    let m = Map { x0: lanes_rect.left() + 6.0, w: lanes_rect.width() - 12.0, t0: app.view.0, t1: app.view.1 };
    let drift_rect = Rect::from_min_max(pos2(lanes_rect.left(), sep_y), rect.max);

    // The separator: drag to share height between the track lanes and the drift viewer.
    let sep = ui.interact(
        Rect::from_min_max(pos2(rect.left(), sep_y - 4.0), pos2(rect.right(), sep_y + 4.0)),
        ui.id().with("drift-separator"),
        Sense::drag(),
    );
    if sep.hovered() || sep.dragged() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeVertical);
    }
    if sep.dragged() {
        app.tracks_extra = (app.tracks_extra + sep.drag_delta().y).clamp(0.0, extra);
    }
    // Drift viewer: Shift+scroll moves its range, Ctrl+Shift+scroll scales it, double-click fits.
    let over_drift = resp.hover_pos().is_some_and(|h| drift_rect.contains(h));
    let (shift, ctrl) = ui.input(|i| (i.modifiers.shift, i.modifiers.command || i.modifiers.ctrl));
    if over_drift && shift {
        let (lo, hi) = drift_range(app);
        // Ctrl+scroll arrives as a zoom factor, plain scroll as a delta.
        let (d, zoom) =
            ui.input(|i| ((i.smooth_scroll_delta.y + i.smooth_scroll_delta.x) as f64, i.zoom_delta() as f64));
        let d = if ctrl && zoom != 1.0 { zoom.ln() * 300.0 } else { d };
        if d != 0.0 {
            let span = hi - lo;
            app.drift_y = Some(if !ctrl {
                let ms = d / off_h.max(1.0) as f64 * span;
                (lo + ms, hi + ms)
            } else {
                let f = (-d / 300.0).exp();
                let ptr = resp.hover_pos().unwrap();
                let lane_top = sep_y + 10.0;
                let lane_h = (off_h - 20.0).max(1.0);
                let at = hi - ((ptr.y - lane_top) / lane_h).clamp(0.0, 1.0) as f64 * span;
                let span2 = (span * f).clamp(4.0, 200_000.0);
                let k = (at - lo) / span;
                (at - k * span2, at - k * span2 + span2)
            });
        }
    }
    if over_drift && resp.double_clicked() {
        app.drift_y = None;
    }
    let drift_scroll = over_drift && shift;
    let sep_active = sep.hovered() || sep.dragged();

    // Interaction: click seeks, drag pans, scroll zooms around the pointer.
    if resp.hovered() && !drift_scroll && !sep_active {
        let (scroll, zoom) = ui.input(|i| (i.smooth_scroll_delta, i.zoom_delta()));
        let factor = if zoom != 1.0 { 1.0 / zoom as f64 } else { (-(scroll.y as f64) / 300.0).exp() };
        if (factor - 1.0).abs() > 1e-4 {
            if let Some(ptr) = resp.hover_pos().filter(|p| lanes_rect.contains(*p)) {
                let tc = m.t(ptr.x);
                let span = ((app.view.1 - app.view.0) * factor).clamp(10.0, dur);
                let a = tc - (tc - app.view.0) * span / (app.view.1 - app.view.0);
                let a = a.clamp(0.0, (dur - span).max(0.0));
                app.view = (a, a + span);
            }
        }
    }
    if resp.dragged() && resp.drag_delta().x != 0.0 && !sep_active {
        let dt = -(resp.drag_delta().x as f64) / m.w as f64 * (app.view.1 - app.view.0);
        let span = app.view.1 - app.view.0;
        let a = (app.view.0 + dt).clamp(0.0, (dur - span).max(0.0));
        app.view = (a, a + span);
    }
    if resp.clicked() {
        if let Some(ptr) = resp.interact_pointer_pos().filter(|p| lanes_rect.contains(*p)) {
            let t = m.t(ptr.x).clamp(0.0, dur);
            if let Some(pl) = &mut app.player {
                pl.seek(t);
            }
        }
    }

    // Lane label: title, optional sub-line, kept clear of the lines above and below.
    let label = |y: f32, h: f32, title: &str, sub: &str, color: Option<Color32>| {
        let r = Rect::from_min_size(pos2(rect.left(), y), vec2(LABEL_W, h));
        let (ty, sy) = if sub.is_empty() { (r.center().y, 0.0) } else { (r.center().y - 8.0, r.center().y + 8.0) };
        if let Some(c) = color {
            p.circle_filled(pos2(r.left() + 14.0, ty), 4.0, c);
        }
        let x = r.left() + if color.is_some() { 26.0 } else { 12.0 };
        p.text(pos2(x, ty), Align2::LEFT_CENTER, title, FontId::proportional(12.5), theme::TEXT_2);
        if !sub.is_empty() {
            p.text(pos2(x, sy), Align2::LEFT_CENTER, sub, FontId::proportional(11.0), theme::FAINT);
        }
    };
    p.line_segment(
        [pos2(lanes_rect.left(), rect.top()), pos2(lanes_rect.left(), rect.bottom())],
        Stroke::new(1.0_f32, theme::LINE_SOFT),
    );

    // Ruler.
    let mut y = rect.top();
    let step = tick_step(app.view.1 - app.view.0, m.w);
    let mut t = (app.view.0 / step).ceil() * step;
    while t <= app.view.1 {
        let x = m.x(t);
        p.line_segment([pos2(x, y + RULER_H - 5.0), pos2(x, y + RULER_H)], Stroke::new(1.0_f32, theme::LINE));
        p.text(pos2(x + 3.0, y + 4.0), Align2::LEFT_TOP, label_hm(t, step), FontId::monospace(10.5), theme::FAINT);
        t += step;
    }
    for c in app.checks() {
        if let Some(t) = c.time.filter(|t| *t >= app.view.0 && *t <= app.view.1) {
            icon::diamond(
                &p,
                pos2(m.x(t), y + RULER_H / 2.0 + 1.0),
                10.0,
                if c.warn { theme::WARN } else { theme::MUTED },
            );
        }
    }
    y += RULER_H;
    p.line_segment([pos2(rect.left(), y), pos2(rect.right(), y)], Stroke::new(1.0_f32, theme::LINE_SOFT));

    // Picture.
    label(y, pic_h, "Picture", "", None);
    let lane = Rect::from_min_size(pos2(m.x0, y + 3.0), vec2(m.w, pic_h - 6.0));
    let n = app.lanes.thumbs.len().max(1);
    let per = dur / n as f64;
    let pc = p.with_clip_rect(lane);
    for (k, (_, tex)) in app.lanes.thumbs.iter().enumerate() {
        let (a, b) = (m.x(k as f64 * per), m.x((k + 1) as f64 * per));
        if b < lane.left() || a > lane.right() {
            continue;
        }
        let r = Rect::from_min_max(pos2(a + 0.5, lane.top()), pos2(b - 0.5, lane.bottom()));
        match tex {
            Some(tex) => {
                // Keep the picture's aspect: crop the middle of the thumbnail to the cell.
                let aspect = tex.size()[0] as f32 / tex.size()[1] as f32;
                let want = r.width() / r.height();
                let uv = if want < aspect {
                    let f = want / aspect;
                    Rect::from_min_max(pos2(0.5 - f / 2.0, 0.0), pos2(0.5 + f / 2.0, 1.0))
                } else {
                    let f = aspect / want;
                    Rect::from_min_max(pos2(0.0, 0.5 - f / 2.0), pos2(1.0, 0.5 + f / 2.0))
                };
                pc.image(tex.id(), r, uv, Color32::WHITE);
            }
            None => {
                pc.rect_filled(r, 1.0, theme::RAISED);
            }
        }
    }
    y += pic_h;

    // Target audio level.
    let ref_label = app
        .target_info()
        .and_then(|t| {
            let k = app.plan_ok().and_then(|p| p.donors.first()).map(|d| d.target_ref_track).unwrap_or(0);
            t.audio.get(k).map(|a| format!("a{} {}", a.order, a.language.as_deref().unwrap_or("und")))
        })
        .unwrap_or_default();
    label(y, aud_h, "Target audio", &ref_label, None);
    let lane = Rect::from_min_size(pos2(m.x0, y + 3.0), vec2(m.w, aud_h - 6.0));
    match &app.lanes.level {
        Some(lv) if !lv.is_empty() => {
            let pc = p.with_clip_rect(lane);
            let cols = lane.width().max(1.0) as usize;
            for c in 0..cols {
                let ta = m.t(lane.left() + c as f32);
                let tb = m.t(lane.left() + c as f32 + 1.0);
                let ia = ((ta / dur) * lv.len() as f64).floor().max(0.0) as usize;
                let ib = (((tb / dur) * lv.len() as f64).ceil() as usize).clamp(ia + 1, lv.len());
                if ia >= lv.len() {
                    break;
                }
                let v = lv[ia..ib].iter().copied().fold(0.0f32, f32::max);
                let h = (v * lane.height()).max(1.0);
                let x = lane.left() + c as f32 + 0.5;
                pc.line_segment(
                    [pos2(x, lane.center().y - h / 2.0), pos2(x, lane.center().y + h / 2.0)],
                    Stroke::new(1.0_f32, Color32::from_rgb(91, 100, 112)),
                );
            }
        }
        _ => {
            let msg = if app.lanes.level_loading {
                "loading the audio level…"
            } else {
                "audio level appears after the analysis"
            };
            p.text(
                lane.left_center() + vec2(4.0, 0.0),
                Align2::LEFT_CENTER,
                msg,
                FontId::proportional(11.5),
                theme::FAINT,
            );
        }
    }
    y += aud_h;

    // Donor lanes.
    if lanes.is_empty() {
        label(y, donor_h, "Donors", "", None);
        p.text(
            pos2(m.x0 + 4.0, y + donor_h / 2.0),
            Align2::LEFT_CENTER,
            "add a donor to see where its dub plays",
            FontId::proportional(11.5),
            theme::FAINT,
        );
        y += donor_h;
    }
    let nudge = app.nudge_focus();
    for &i in &lanes {
        let d = &app.donors[i];
        let color = theme::donor(i);
        let added = {
            let a = d.audio.iter().filter(|x| **x).count();
            let s = d.subs.iter().filter(|x| **x).count();
            let n = |k: usize, one: &str, many: &str| format!("{k} {}", if k == 1 { one } else { many });
            match (a, s) {
                (0, s) => n(s, "subtitle track", "subtitle tracks"),
                (a, 0) => n(a, "audio track", "audio tracks"),
                (a, s) => format!("{}, {}", n(a, "audio", "audio"), n(s, "subtitle track", "subtitle tracks")),
            }
        };
        label(y, donor_h, &format!("D{} {}", i + 1, short(&d.src.name(), 18)), &added, Some(color));
        let lane = Rect::from_min_size(pos2(m.x0, y + 6.0), vec2(m.w, donor_h - 12.0));
        let pc = p.with_clip_rect(Rect::from_min_max(pos2(lane.left(), rect.top()), pos2(lane.right(), rect.bottom())));
        let plan = app.plan_ok().and_then(|pl| app.plan_donors.iter().position(|&k| k == i).map(|k| &pl.donors[k]));
        match (&d.analysis, plan) {
            (Some(a), _) => {
                // Segments from the plan when there is one (nudge, single-offset choice applied).
                let segs: Vec<(f64, f64)> = match plan {
                    Some(dp) => dp
                        .segments
                        .iter()
                        .enumerate()
                        .map(|(k, s)| (s.start, dp.segments.get(k + 1).map(|n| n.start).unwrap_or(dur)))
                        .collect(),
                    None => a.segments.iter().map(|s| (s.start, s.end)).collect(),
                };
                // Segment blocks, dimmed under the dub's waveform (placed through the plan, so
                // nudges and splices show).
                let wave = app.lanes.donor_levels.iter().find(|l| l.0 == i);
                for (k, (s0, s1)) in segs.iter().enumerate() {
                    let r = Rect::from_min_max(pos2(m.x(*s0), lane.top()), pos2(m.x(*s1) - 1.0, lane.bottom()));
                    let alpha = if wave.is_some() {
                        0.22
                    } else if k % 2 == 0 {
                        1.0
                    } else {
                        0.72
                    };
                    pc.rect_filled(r, 2.0, color.gamma_multiply(if k % 2 == 0 { alpha } else { alpha * 0.75 }));
                }
                if let (Some((_, lv, ddur)), Some(dp)) = (wave, plan) {
                    if !lv.is_empty() && *ddur > 0.0 {
                        let cols = lane.width().max(1.0) as usize;
                        for c in 0..cols {
                            let x = lane.left() + c as f32 + 0.5;
                            let t = m.t(x);
                            if dp.gaps.iter().any(|g| t >= g.start && t < g.end) {
                                continue;
                            }
                            let off = dp.offset_at(t);
                            let span = (m.t(x + 1.0) - t).max(1e-6) * dp.speed.factor;
                            let d0 = (t - off) * dp.speed.factor;
                            if d0 < 0.0 || d0 >= *ddur {
                                continue;
                            }
                            let ia = ((d0 / ddur) * lv.len() as f64) as usize;
                            let ib = ((((d0 + span) / ddur) * lv.len() as f64).ceil() as usize).clamp(ia + 1, lv.len());
                            let v = lv[ia.min(lv.len() - 1)..ib].iter().copied().fold(0.0f32, f32::max);
                            let h = (v * lane.height()).max(1.0);
                            pc.line_segment(
                                [pos2(x, lane.center().y - h / 2.0), pos2(x, lane.center().y + h / 2.0)],
                                Stroke::new(1.0_f32, color),
                            );
                        }
                    }
                }
                // Segment edges: a crisp line across the lane with caps above and below (a splice
                // mark), clear over the waveform.
                for (s0, _) in segs.iter().skip(1) {
                    let x = m.x(*s0).round() + 0.5;
                    if x < lane.left() || x > lane.right() {
                        continue;
                    }
                    let edge = Color32::from_rgb(214, 220, 228);
                    pc.line_segment(
                        [pos2(x, lane.top() - 3.0), pos2(x, lane.bottom() + 3.0)],
                        Stroke::new(1.5_f32, edge),
                    );
                    pc.line_segment(
                        [pos2(x - 3.0, lane.top() - 3.0), pos2(x + 3.0, lane.top() - 3.0)],
                        Stroke::new(1.5_f32, edge),
                    );
                    pc.line_segment(
                        [pos2(x - 3.0, lane.bottom() + 3.0), pos2(x + 3.0, lane.bottom() + 3.0)],
                        Stroke::new(1.5_f32, edge),
                    );
                }
                // The segment the player's nudge works on.
                if let Some((nd, Some(k))) = nudge {
                    if nd == i {
                        if let Some((s0, s1)) = segs.get(k) {
                            let r = Rect::from_min_max(
                                pos2(m.x(*s0), lane.top() - 2.0),
                                pos2(m.x(*s1) - 1.0, lane.bottom() + 2.0),
                            );
                            pc.rect_stroke(r, 3.0, Stroke::new(1.5_f32, theme::ACCENT), egui::StrokeKind::Outside);
                        }
                    }
                }
                let gaps = plan.map(|dp| dp.gaps.clone()).unwrap_or_else(|| a.gaps.clone());
                let fill = plan.map(|dp| dp.fill).unwrap_or(app.settings.fill);
                for g in &gaps {
                    let r = Rect::from_min_max(
                        pos2(m.x(g.start), lane.top()),
                        pos2(m.x(g.end).max(m.x(g.start) + 3.0), lane.bottom()),
                    );
                    if fill {
                        theme::hatch(&pc, r);
                    } else {
                        pc.rect_filled(r, 0.0, theme::BG);
                    }
                    if g.kind == GapKind::Cut && !g.by_video && g.uncertainty > 0.5 {
                        pc.rect_stroke(r, 0.0, Stroke::new(1.0_f32, theme::WARN), egui::StrokeKind::Outside);
                    }
                }
            }
            (None, _) => {
                let msg = if app.busy() { "measuring…" } else { "not analyzed yet" };
                p.text(
                    lane.left_center() + vec2(4.0, 0.0),
                    Align2::LEFT_CENTER,
                    msg,
                    FontId::proportional(11.5),
                    theme::FAINT,
                );
            }
        }
        y += donor_h;
    }

    // Measurement lane.
    let sep_c = if sep_active { theme::ACCENT } else { theme::LINE };
    p.line_segment(
        [pos2(rect.left(), y), pos2(rect.right(), y)],
        Stroke::new(if sep_active { 2.0_f32 } else { 1.0_f32 }, sep_c),
    );
    offsets(app, &p, &m, Rect::from_min_size(pos2(rect.left(), y), vec2(rect.width(), off_h)), dur);

    // Loop range: shaded across the lanes, bracketed on the ruler.
    if let Some((a, b)) = app.player.as_ref().and_then(|pl| pl.loop_range()) {
        let (xa, xb) = (m.x(a).max(lanes_rect.left()), m.x(b).min(lanes_rect.right()));
        if xb > xa {
            let lc = Color32::from_rgb(156, 195, 255);
            p.rect_filled(
                Rect::from_min_max(pos2(xa, rect.top() + RULER_H), pos2(xb, rect.bottom())),
                0.0,
                lc.gamma_multiply(0.07),
            );
            let s = Stroke::new(1.5_f32, lc);
            for (x, dir) in [(xa, 1.0), (xb, -1.0)] {
                p.line_segment([pos2(x, rect.top() + 3.0), pos2(x, rect.top() + RULER_H - 2.0)], s);
                p.line_segment([pos2(x, rect.top() + 3.0), pos2(x + dir * 5.0, rect.top() + 3.0)], s);
                p.line_segment(
                    [pos2(x, rect.top() + RULER_H - 2.0), pos2(x + dir * 5.0, rect.top() + RULER_H - 2.0)],
                    s,
                );
            }
        }
    }
    // Playhead.
    if let Some(pl) = &app.player {
        let x = m.x(pl.position);
        if x >= lanes_rect.left() && x <= lanes_rect.right() {
            p.line_segment([pos2(x, rect.top()), pos2(x, rect.bottom())], Stroke::new(1.5_f32, theme::PLAYHEAD));
        }
    }
    // Hover readout.
    if let Some(h) = resp.hover_pos().filter(|h| lanes_rect.contains(*h)) {
        p.line_segment(
            [pos2(h.x, rect.top()), pos2(h.x, rect.bottom())],
            Stroke::new(1.0_f32, Color32::from_white_alpha(40)),
        );
        let t = m.t(h.x);
        let mut text = hover_text(app, t);
        if over_drift {
            text.push_str("\nShift+scroll moves the drift range, Ctrl+Shift+scroll scales it, double-click fits it");
        }
        resp.clone().on_hover_text_at_pointer(text);
    }
}

fn short(s: &str, n: usize) -> String {
    if s.chars().count() <= n { s.to_string() } else { format!("{}…", s.chars().take(n - 1).collect::<String>()) }
}

fn legend(ui: &mut egui::Ui) {
    let item = |ui: &mut egui::Ui, draw: &dyn Fn(&egui::Painter, Rect), text: &str| {
        let (r, _) = ui.allocate_exact_size(vec2(12.0, 12.0), Sense::hover());
        draw(ui.painter(), r);
        ui.label(egui::RichText::new(text).color(theme::MUTED).size(12.0));
        ui.add_space(6.0);
    };
    item(
        ui,
        &|p, r| {
            p.rect_filled(r.shrink(1.0), 2.0, theme::donor(0));
        },
        "dub plays",
    );
    item(ui, &|p, r| theme::hatch(p, r.shrink(1.0)), "original audio fills");
    item(ui, &|p, r| icon::diamond(p, r.center(), 10.0, theme::WARN), "check here");
}

fn hover_text(app: &App, t: f64) -> String {
    let mut s = hms(t);
    for &i in &app.active_donors() {
        let Some(a) = &app.donors[i].analysis else { continue };
        if let Some(g) = a.gaps.iter().find(|g| t >= g.start && t < g.end) {
            let kind = match g.kind {
                GapKind::Lead => "before the dub starts",
                GapKind::Cut => "scene the donor lacks",
                GapKind::Tail => "after the dub ends",
            };
            s.push_str(&format!("\nD{}: original audio ({kind})", i + 1));
        } else if let Some(seg) = a.segments.iter().find(|x| t >= x.start && t < x.end) {
            s.push_str(&format!("\nD{}: offset {:+.3} s", i + 1, seg.offset));
        }
    }
    s
}

/// Offsets per probe (deviation from one offset, ms) and the planned levels; after a mux, the
/// verification's deviations instead.
fn offsets(app: &App, p: &egui::Painter, m: &Map, r: Rect, _dur: f64) {
    let lane = Rect::from_min_max(pos2(m.x0, r.top() + 10.0), pos2(m.x0 + m.w, r.bottom() - 10.0));
    let i = app.focus_donor;
    let analysis = app.donors.get(i).and_then(|d| d.analysis.as_ref());
    // Before: the donor's offsets per probe (deviation from one offset) and the planned levels.
    type Points = Vec<(f64, f64)>;
    type Levels = Vec<(f64, f64, f64)>;
    // Levels from the plan when there is one: nudges move them at once.
    let plan = app.plan_ok().and_then(|pl| app.plan_donors.iter().position(|&k| k == i).map(|k| &pl.donors[k]));
    let (before, levels): (Points, Levels) = match analysis {
        Some(a) => (
            a.probes.iter().filter(|x| x.confident).map(|x| (x.target_time, x.residual * 1000.0)).collect(),
            match plan {
                Some(dp) if dp.segments.len() == a.segments.len() => dp
                    .segments
                    .iter()
                    .zip(&a.segments)
                    .map(|(ps, s)| (s.start, s.end, (ps.offset - a.offset) * 1000.0))
                    .collect(),
                Some(dp) => {
                    let end = a.segments.last().map(|s| s.end).unwrap_or(0.0);
                    dp.segments.iter().map(|ps| (ps.start, end, (ps.offset - a.offset) * 1000.0)).collect()
                }
                None => a.segments.iter().map(|s| (s.start, s.end, (s.offset - a.offset) * 1000.0)).collect(),
            },
        ),
        None => (
            app.live
                .iter()
                .filter(|(d, x)| *d == i && x.confident)
                .map(|(_, x)| (x.target_time, x.residual * 1000.0))
                .collect(),
            vec![],
        ),
    };
    // After: the verification's deviation of the written tracks from the target (should hug 0).
    let after: Vec<(f64, f64)> =
        app.verify_live.iter().filter(|x| x.confident).map(|x| (x.target_time, x.residual * 1000.0)).collect();

    let tx = |y: f32, text: &str, size: f32, c: Color32| {
        p.text(pos2(r.left() + 12.0, y), Align2::LEFT_CENTER, text, FontId::proportional(size), c);
    };
    tx(r.top() + 20.0, &format!("Offsets D{}", i + 1), 12.5, theme::TEXT_2);
    tx(r.top() + 36.0, "drift vs one offset, ms", 11.0, theme::FAINT);

    if !after.is_empty() {
        p.circle_filled(pos2(r.left() + 16.0, r.top() + 54.0), 3.0, theme::PROBE);
        p.text(
            pos2(r.left() + 22.0, r.top() + 54.0),
            Align2::LEFT_CENTER,
            "before",
            FontId::proportional(11.0),
            theme::FAINT,
        );
        p.circle_filled(pos2(r.left() + 76.0, r.top() + 54.0), 3.0, theme::GOOD);
        p.text(
            pos2(r.left() + 82.0, r.top() + 54.0),
            Align2::LEFT_CENTER,
            "after mux",
            FontId::proportional(11.0),
            theme::FAINT,
        );
    }
    if before.is_empty() && levels.is_empty() && after.is_empty() {
        p.text(
            lane.left_center() + vec2(4.0, 0.0),
            Align2::LEFT_CENTER,
            "measurements appear during the analysis",
            FontId::proportional(11.5),
            theme::FAINT,
        );
        return;
    }
    let (lo, hi) = drift_range(app);
    // The segment the player's nudge works on.
    if let (Some((nd, Some(k))), Some(a)) = (app.nudge_focus(), analysis) {
        if nd == i {
            if let Some(sg) = a.segments.get(k) {
                let band = Rect::from_min_max(
                    pos2(m.x(sg.start).max(lane.left()), lane.top() - 8.0),
                    pos2(m.x(sg.end).min(lane.right()), lane.bottom() + 8.0),
                );
                if band.width() > 0.0 {
                    p.rect_filled(band, 0.0, theme::ACCENT.gamma_multiply(0.10));
                }
            }
        }
    }
    let y = |v: f64| lane.bottom() - ((v - lo) / (hi - lo)) as f32 * lane.height();
    let pc = p.with_clip_rect(lane.expand2(vec2(4.0, 8.0)));

    // Vertical axis: about four grid lines at round steps, labels at the right edge of the label column.
    let span = hi - lo;
    let step = [5.0, 10.0, 20.0, 25.0, 50.0, 100.0, 200.0, 250.0, 500.0, 1000.0, 2000.0, 5000.0]
        .into_iter()
        .find(|st| span / st <= 5.0)
        .unwrap_or(10000.0);
    let mut v = (lo / step).ceil() * step;
    while v <= hi {
        let yy = y(v);
        let strong = v == 0.0;
        let c = if strong { theme::LINE } else { theme::LINE_SOFT };
        if strong {
            pc.line_segment([pos2(lane.left(), yy), pos2(lane.right(), yy)], Stroke::new(1.0_f32, c));
        } else {
            let mut x = lane.left();
            while x < lane.right() {
                pc.line_segment([pos2(x, yy), pos2((x + 3.0).min(lane.right()), yy)], Stroke::new(1.0_f32, c));
                x += 7.0;
            }
        }
        let label = if v == 0.0 { "0".to_string() } else { format!("{v:+.0}") };
        p.text(
            pos2(m.x0 - 8.0, yy),
            Align2::RIGHT_CENTER,
            label,
            FontId::monospace(10.0),
            if strong { theme::TEXT_2 } else { theme::FAINT },
        );
        v += step;
    }

    // Segment edges continue as faint dotted guides, tying each level step to the donor lane.
    if let Some(a) = analysis {
        for sg in a.segments.iter().skip(1) {
            let x = m.x(sg.start).round() + 0.5;
            if x < lane.left() || x > lane.right() {
                continue;
            }
            let mut yy = lane.top() - 8.0;
            while yy < lane.bottom() + 8.0 {
                pc.line_segment(
                    [pos2(x, yy), pos2(x, (yy + 2.0).min(lane.bottom() + 8.0))],
                    Stroke::new(1.0_f32, Color32::from_white_alpha(46)),
                );
                yy += 6.0;
            }
        }
    }
    // Planned levels, each labelled with its drift.
    let dc = theme::donor(i);
    for (s0, s1, v) in &levels {
        let (a, b) = (m.x(*s0).max(lane.left()), m.x(*s1).min(lane.right()));
        if b <= a {
            continue;
        }
        let txt = if v.abs() >= 1000.0 { format!("{:+.1} s", v / 1000.0) } else { format!("{v:+.0} ms") };
        if *v > hi || *v < lo {
            let edge = if *v > hi { lane.top() } else { lane.bottom() };
            pc.line_segment([pos2(a, edge), pos2(b, edge)], Stroke::new(2.0_f32, dc.gamma_multiply(0.5)));
            if b - a > 60.0 {
                pc.text(
                    pos2(a + 4.0, edge + if *v > hi { 8.0 } else { -8.0 }),
                    Align2::LEFT_CENTER,
                    format!("{txt} (off scale)"),
                    FontId::proportional(10.5),
                    theme::TEXT_2,
                );
            }
        } else {
            let yy = y(*v);
            pc.line_segment(
                [pos2(a, yy), pos2(b, yy)],
                Stroke::new(2.0_f32, if after.is_empty() { dc } else { dc.gamma_multiply(0.6) }),
            );
            if b - a > 56.0 {
                pc.text(pos2(a + 4.0, yy - 8.0), Align2::LEFT_CENTER, txt, FontId::proportional(10.5), dc);
            }
        }
    }
    let dots = |pts: &[(f64, f64)], c: Color32, rad: f32| {
        for (t, v) in pts {
            let x = m.x(*t);
            if x < lane.left() || x > lane.right() {
                continue;
            }
            pc.circle_filled(Pos2::new(x, y(v.clamp(lo, hi))), rad, c);
        }
    };
    dots(&before, if after.is_empty() { theme::PROBE } else { theme::PROBE.gamma_multiply(0.55) }, 2.0);
    dots(&after, theme::GOOD, 2.2);
}

/// Drift viewer range in ms: the user's (Shift/Alt+scroll) or fitted to the central 80 % of the
/// measurements, so edit steps stay visible next to outliers and a short level far away
/// (Southpaw's credits are 6 % of the probes, 6.8 s off).
fn drift_range(app: &App) -> (f64, f64) {
    if let Some(r) = app.drift_y {
        return r;
    }
    let i = app.focus_donor;
    let mut ys: Vec<f64> = match app.donors.get(i).and_then(|d| d.analysis.as_ref()) {
        Some(a) => a.probes.iter().filter(|x| x.confident).map(|x| x.residual * 1000.0).collect(),
        None => app.live.iter().filter(|(d, x)| *d == i && x.confident).map(|(_, x)| x.residual * 1000.0).collect(),
    };
    ys.extend(app.verify_live.iter().filter(|x| x.confident).map(|x| x.residual * 1000.0));
    ys.sort_by(f64::total_cmp);
    if ys.is_empty() {
        return (-50.0, 50.0);
    }
    let mut lo = ys[(ys.len() as f64 * 0.10) as usize].min(0.0);
    let mut hi = ys[((ys.len() as f64 * 0.90) as usize).min(ys.len() - 1)].max(0.0);
    // Planned levels near the measurements stay in view (a nudge must be seen to move); levels
    // seconds away (Southpaw's credits) stay off-scale.
    if let (Some(a), Some(dp)) = (
        app.donors.get(i).and_then(|d| d.analysis.as_ref()),
        app.plan_ok().and_then(|pl| app.plan_donors.iter().position(|&k| k == i).map(|k| &pl.donors[k])),
    ) {
        for v in dp.segments.iter().map(|s| (s.offset - a.offset) * 1000.0).filter(|v| v.abs() < 1000.0) {
            lo = lo.min(v);
            hi = hi.max(v);
        }
    }
    let mid = (lo + hi) / 2.0;
    let half = ((hi - lo) * 0.6).max(40.0);
    (mid - half, mid + half)
}
