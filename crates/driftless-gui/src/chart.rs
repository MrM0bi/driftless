//! Offset plot: probes, the planned segments, gaps and verification points over the target time.

use crate::app::{App, ChartMode, Phase};
use driftless_core::analyze::Probe;
use driftless_core::report::hms;
use eframe::egui::{self, Color32};
use egui_plot::{Legend, Line, Plot, PlotPoints, Points, Polygon};

const PROBE: Color32 = Color32::from_rgb(230, 180, 60);
const PLAN: Color32 = Color32::from_rgb(90, 160, 255);
const VERIFY: Color32 = Color32::from_rgb(80, 200, 120);
const GAP: Color32 = Color32::from_rgba_premultiplied(60, 25, 20, 60);
const GAP_EDGE: Color32 = Color32::from_rgb(200, 90, 70);

/// Plot x is minutes (round grid lines); labels show h:mm:ss.
fn points(probes: &[Probe], y: impl Fn(&Probe) -> f64) -> Vec<[f64; 2]> {
    probes.iter().filter(|p| p.confident).map(|p| [p.target_time / 60.0, y(p)]).collect()
}

/// Default y view: the central 90 % of the probes. Edit steps are tens of ms; a stray probe or a
/// short level seconds away (credits) would flatten them. Drag or zoom to see the rest.
fn y_range(values: impl Iterator<Item = f64>, min_span: f64) -> (f64, f64) {
    let mut v: Vec<f64> = values.filter(|x| x.is_finite()).collect();
    if v.is_empty() {
        return (-min_span / 2.0, min_span / 2.0);
    }
    v.sort_by(f64::total_cmp);
    let lo = v[(v.len() as f64 * 0.05) as usize];
    let hi = v[((v.len() as f64 * 0.95) as usize).min(v.len() - 1)];
    let mid = (lo + hi) / 2.0;
    let half = ((hi - lo) * 0.6).max(min_span / 2.0);
    (mid - half, mid + half)
}

pub fn show(ui: &mut egui::Ui, app: &App) {
    let duration = app.info(crate::app::Slot::Target).map(|m| m.duration).filter(|d| *d > 0.0).unwrap_or(7200.0);
    let a = app.analysis.as_ref();
    let residual = app.chart == ChartMode::Residual;
    let probes: Vec<[f64; 2]>;
    let mut model: Vec<Vec<[f64; 2]>> = vec![];
    let mut verify: Vec<[f64; 2]> = vec![];
    if residual {
        let src = a.map(|a| &a.probes[..]).unwrap_or(&app.live[..]);
        probes = points(src, |p| p.residual * 1000.0);
        if let Some(a) = a {
            for s in &a.segments {
                let y = (s.offset - a.offset) * 1000.0;
                model.push(vec![[s.start / 60.0, y], [s.end / 60.0, y]]);
            }
        }
        verify = points(&app.verify_live, |p| p.residual * 1000.0);
    } else {
        let src = a.map(|a| &a.probes[..]).unwrap_or(&app.live[..]);
        probes = points(src, |p| p.offset);
        if let Some(a) = a {
            // raw offset = t - donor_time = t - (t - offset) * speed
            for s in &a.segments {
                let y = |t: f64| t - (t - s.offset) * a.speed.factor;
                model.push(vec![[s.start / 60.0, y(s.start)], [s.end / 60.0, y(s.end)]]);
            }
        }
    }
    let min_span = if residual { 100.0 } else { 1.0 };
    let (lo, hi) = y_range(probes.iter().chain(&verify).map(|p| p[1]), min_span);
    let outside = probes.iter().filter(|p| p[1] < lo || p[1] > hi).count();
    let unit = if residual { "ms" } else { "s" };

    // A new id per view resets zoom and pan when the data changes meaning.
    let id = ("offsets", residual, a.is_some(), app.result.is_some());
    let mut plot = Plot::new(id)
        .legend(Legend::default())
        .x_axis_formatter(|m, _| hms(m.value * 60.0))
        .y_axis_label(if residual { "offset vs single-offset fit (ms)" } else { "target - donor (s)" })
        .label_formatter(move |name, p| {
            let v = if unit == "ms" { format!("{:.1} ms", p.y) } else { format!("{:.3} s", p.y) };
            if name.is_empty() {
                format!("{}  {v}", hms(p.x * 60.0))
            } else {
                format!("{name}\n{}  {v}", hms(p.x * 60.0))
            }
        })
        .default_x_bounds(0.0, duration / 60.0)
        .default_y_bounds(lo, hi)
        .allow_scroll(false);
    if app.busy() {
        // Follow the live probes while measuring.
        plot = plot.reset();
    }
    if outside > 0 {
        ui.label(
            egui::RichText::new(format!(
                "{outside} probe(s) outside the view: drag or zoom to see them, double-click resets"
            ))
            .weak()
            .small(),
        );
    }
    plot.show(ui, |p| {
        if let Some(a) = a {
            for (i, g) in a.gaps.iter().enumerate() {
                let name = if app.settings.fill { "gap (original audio)" } else { "gap (silence)" };
                let (x0, x1, span) = (g.start / 60.0, g.end / 60.0, (hi - lo) * 50.0);
                let rect = vec![[x0, lo - span], [x1, lo - span], [x1, hi + span], [x0, hi + span]];
                p.polygon(
                    Polygon::new(name, PlotPoints::from(rect))
                        .fill_color(GAP)
                        .stroke(egui::Stroke::new(1.0_f32, GAP_EDGE))
                        .allow_hover(i == 0),
                );
            }
        }
        p.points(Points::new("probes", PlotPoints::from(probes)).color(PROBE).radius(2.0_f32));
        for seg in model {
            p.line(Line::new("plan", PlotPoints::from(seg)).color(PLAN).width(2.0_f32));
        }
        if !verify.is_empty() || app.phase == Phase::Muxing {
            p.points(Points::new("verify", PlotPoints::from(verify)).color(VERIFY).radius(2.5_f32));
        }
    });
}
