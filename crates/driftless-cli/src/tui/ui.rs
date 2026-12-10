//! Rendering. Layout: files and options on top, offset chart and plan/result in the middle,
//! progress, log and key hints at the bottom; pickers and dialogs as centred popups.

use super::picker::human_size;
use super::{App, ChartMode, Field, LogKind, Phase, Popup};
use driftless_core::analyze::Probe;
use driftless_core::report;
use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style, Stylize};
use ratatui::symbols::Marker;
use ratatui::text::{Line, Span, Text};
use ratatui::widgets::{
    Axis, Block, Borders, Chart, Clear, Dataset, Gauge, GraphType, List, ListItem, Paragraph, Wrap,
};

const ACCENT: Color = Color::Cyan;
const DIM: Style = Style::new().fg(Color::DarkGray);

pub fn draw(f: &mut Frame, app: &mut App) {
    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(10),
            Constraint::Min(12),
            Constraint::Length(3),
            Constraint::Length(8),
            Constraint::Length(1),
        ])
        .split(f.area());
    files(f, app, rows[0]);
    let mid = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(58), Constraint::Percentage(42)])
        .split(rows[1]);
    chart(f, app, mid[0]);
    side(f, app, mid[1]);
    gauge(f, app, rows[2]);
    log(f, app, rows[3]);
    keys(f, app, rows[4]);
    match &mut app.popup {
        Some(Popup::Picker(_)) => picker(f, app),
        Some(Popup::Confirm { overwrite }) => {
            let o = *overwrite;
            confirm(f, app, o)
        }
        Some(Popup::Help) => help(f),
        None => {}
    }
}

fn label(app: &App, field: Field, text: &str) -> Span<'static> {
    if app.field() == field && app.popup.is_none() {
        Span::styled(text.to_string(), Style::new().fg(Color::Black).bg(ACCENT).add_modifier(Modifier::BOLD))
    } else {
        Span::styled(text.to_string(), Style::new().fg(ACCENT))
    }
}

fn value(app: &App, field: Field, v: &str, placeholder: &str) -> Span<'static> {
    let focused = app.field() == field && app.popup.is_none();
    let cursor = if focused { "▏" } else { "" };
    if v.is_empty() { Span::styled(format!("{placeholder}{cursor}"), DIM) } else { Span::raw(format!("{v}{cursor}")) }
}

fn info_line(info: &Option<Result<driftless_core::MediaInfo, String>>, path: &str) -> Line<'static> {
    match info {
        _ if path.trim().is_empty() => Line::from(""),
        None => Line::styled("          probing...", DIM),
        Some(Ok(m)) => Line::styled(format!("          {}", report::media_line(m)), DIM),
        Some(Err(e)) => Line::styled(format!("          {e}"), Style::new().fg(Color::Red)),
    }
}

fn files(f: &mut Frame, app: &App, area: Rect) {
    let planned = app.plan.as_ref().and_then(|p| p.as_ref().ok()).map(|p| format!("auto: {}", p.output.display()));
    let check = |b: bool| if b { "[x]" } else { "[ ]" };
    let lines = vec![
        Line::from(vec![
            label(app, Field::Target, " Target "),
            Span::raw(" "),
            value(app, Field::Target, &app.target, "video to keep (Enter or F2 to browse)"),
        ]),
        info_line(&app.target_info, &app.target),
        Line::from(vec![
            label(app, Field::Donor, " Donor  "),
            Span::raw(" "),
            value(app, Field::Donor, &app.donor, "release or audio file carrying the dub"),
        ]),
        info_line(&app.donor_info, &app.donor),
        Line::from(vec![
            label(app, Field::Output, " Output "),
            Span::raw(" "),
            value(
                app,
                Field::Output,
                &app.output,
                planned.as_deref().unwrap_or("auto: <target>.<lang>.mkv next to the target"),
            ),
        ]),
        Line::from(""),
        Line::from(vec![
            label(app, Field::Lang, " Lang "),
            Span::raw(" "),
            value(app, Field::Lang, &app.lang, "auto"),
            Span::raw("   "),
            label(app, Field::DubTrack, " Dub track "),
            Span::raw(" "),
            value(app, Field::DubTrack, &app.dub_track, "auto"),
            Span::raw("   "),
            label(app, Field::Codec, " Codec "),
            Span::raw(format!(" ◂ {} ▸", app.codec_name())),
            Span::raw("   "),
            label(app, Field::Nudge, " Nudge ms "),
            Span::raw(" "),
            value(app, Field::Nudge, &app.nudge, "0"),
        ]),
        Line::from(vec![
            label(app, Field::Default, " Default track "),
            Span::raw(format!(" {}", check(app.default))),
            Span::raw("   "),
            label(app, Field::Linear, " Single offset "),
            Span::raw(format!(" {}", check(app.linear))),
            Span::raw("   "),
            label(app, Field::Fill, " Fill gaps "),
            Span::raw(format!(" {}", check(app.fill))),
            Span::raw("   "),
            label(app, Field::Threshold, " Verify ≤ ms "),
            Span::raw(" "),
            value(app, Field::Threshold, &app.threshold, "40"),
        ]),
    ];
    let block = Block::default().borders(Borders::ALL).title(Line::from(" driftless ").bold().fg(ACCENT));
    f.render_widget(Paragraph::new(lines).block(block), area);
}

/// Points of confident probes; y is chosen by `y`.
fn points(probes: &[Probe], y: impl Fn(&Probe) -> f64) -> Vec<(f64, f64)> {
    probes.iter().filter(|p| p.confident).map(|p| (p.target_time / 60.0, y(p))).collect()
}

fn bounds(values: impl Iterator<Item = f64>, min_span: f64) -> [f64; 2] {
    let mut v: Vec<f64> = values.filter(|x| x.is_finite()).collect();
    if v.is_empty() {
        return [-min_span / 2.0, min_span / 2.0];
    }
    v.sort_by(f64::total_cmp);
    let lo = v[(v.len() as f64 * 0.02) as usize];
    let hi = v[((v.len() as f64 * 0.98) as usize).min(v.len() - 1)];
    let mid = (lo + hi) / 2.0;
    let half = ((hi - lo) * 0.6).max(min_span / 2.0);
    [mid - half, mid + half]
}

fn chart(f: &mut Frame, app: &App, area: Rect) {
    let duration = app
        .target_info
        .as_ref()
        .and_then(|r| r.as_ref().ok())
        .map(|m| m.duration / 60.0)
        .filter(|d| *d > 0.0)
        .unwrap_or(120.0);
    let (probe_pts, model_pts, verify_pts, title, unit) = match (app.chart, &app.analysis) {
        (ChartMode::Residual, Some(a)) => {
            let model: Vec<(f64, f64)> = a
                .segments
                .iter()
                .flat_map(|s| {
                    let y = (s.offset - a.offset) * 1000.0;
                    [(s.start / 60.0, y), (s.end / 60.0, y)]
                })
                .collect();
            (
                points(&a.probes, |p| p.residual * 1000.0),
                model,
                points(&app.verify_live, |p| p.residual * 1000.0),
                " offset vs single-offset fit (ms) · F3 raw curve ",
                "ms",
            )
        }
        (ChartMode::Residual, None) => (
            points(&app.live, |p| p.residual * 1000.0),
            vec![],
            points(&app.verify_live, |p| p.residual * 1000.0),
            " offset vs coarse line (ms), live · F3 raw curve ",
            "ms",
        ),
        (ChartMode::Offset, a) => {
            let a = a.as_ref();
            let src = a.map(|a| &a.probes[..]).unwrap_or(&app.live[..]);
            let model: Vec<(f64, f64)> = a
                .map(|a| {
                    // raw offset = t - donor_time = t - (t - offset) * speed
                    a.segments
                        .iter()
                        .flat_map(|s| {
                            let y = |t: f64| t - (t - s.offset) * a.speed.factor;
                            [(s.start / 60.0, y(s.start)), (s.end / 60.0, y(s.end))]
                        })
                        .collect()
                })
                .unwrap_or_default();
            (points(src, |p| p.offset), model, vec![], " offset curve: target - donor (s) · F3 residual ", "s")
        }
    };
    let min_span = if unit == "ms" { 100.0 } else { 1.0 };
    let y = bounds(probe_pts.iter().chain(&verify_pts).chain(&model_pts).map(|p| p.1), min_span);
    let mut sets = vec![
        Dataset::default()
            .name("probes")
            .marker(Marker::Braille)
            .graph_type(GraphType::Scatter)
            .style(Style::new().fg(Color::Yellow))
            .data(&probe_pts),
    ];
    if !model_pts.is_empty() {
        sets.push(
            Dataset::default()
                .name("plan")
                .marker(Marker::Braille)
                .graph_type(GraphType::Line)
                .style(Style::new().fg(ACCENT))
                .data(&model_pts),
        );
    }
    if !verify_pts.is_empty() {
        sets.push(
            Dataset::default()
                .name("verify")
                .marker(Marker::Dot)
                .graph_type(GraphType::Scatter)
                .style(Style::new().fg(Color::Green))
                .data(&verify_pts),
        );
    }
    let fmt = |v: f64| if unit == "ms" { format!("{v:.0}") } else { format!("{v:.2}") };
    let chart = Chart::new(sets)
        .block(Block::default().borders(Borders::ALL).title(title))
        .x_axis(
            Axis::default()
                .bounds([0.0, duration])
                .labels(["0".to_string(), format!("{:.0}", duration / 2.0), format!("{duration:.0} min")])
                .style(DIM),
        )
        .y_axis(Axis::default().bounds(y).labels([fmt(y[0]), fmt((y[0] + y[1]) / 2.0), fmt(y[1])]).style(DIM));
    f.render_widget(chart, area);
}

fn side(f: &mut Frame, app: &App, area: Rect) {
    let mut text: Vec<Line> = vec![];
    if let Some(r) = &app.result {
        let (s, c) = if r.pass { ("PASS", Color::Green) } else { ("FAIL", Color::Red) };
        text.push(Line::styled(format!(" {s} "), Style::new().fg(Color::Black).bg(c).bold()));
        for l in report::verification_lines(&r.verification) {
            let style = if l.contains("FAIL") { Style::new().fg(Color::Red) } else { Style::new() };
            text.push(Line::styled(l, style));
        }
        if let Some(p) = &r.file {
            text.push(Line::from(""));
            text.push(Line::from(format!("file: {}", p.display())));
        }
    } else if let Some(plan) = &app.plan {
        match plan {
            Ok(p) => {
                if let (Some(a), Some(Ok(t)), Some(Ok(d))) = (&app.analysis, &app.target_info, &app.donor_info) {
                    text.push(Line::from(format!("speed {}", a.speed.describe())).bold());
                    text.push(Line::from(report::stats_line("1 offset", &a.linear_stats)));
                    if a.segments.len() > 1 {
                        text.push(Line::from(report::stats_line("segments", &a.stats)));
                    }
                    for w in &a.warnings {
                        text.push(Line::styled(format!("! {w}"), Style::new().fg(Color::Yellow)));
                    }
                    text.push(Line::from(""));
                    for l in report::plan_lines(p, t, std::slice::from_ref(d)) {
                        text.push(Line::from(l));
                    }
                    text.push(Line::from(""));
                    text.push(Line::styled("F6 mux + verify", Style::new().fg(ACCENT)));
                }
            }
            Err(e) => text.push(Line::styled(format!("plan: {e}"), Style::new().fg(Color::Red))),
        }
    } else {
        text.extend([
            Line::from("1. Target: the release whose video you keep."),
            Line::from("2. Donor: a release (or audio file) with the dub."),
            Line::from("3. F5 analyzes: speed, offset, edit steps."),
            Line::from("4. Check the plan, adjust options, F6 to mux."),
            Line::from("5. The output is re-measured; it is kept only"),
            Line::from("   if it passes."),
            Line::from(""),
            Line::styled("F1 help", DIM),
        ]);
    }
    let title = if app.result.is_some() { " result " } else { " plan " };
    f.render_widget(
        Paragraph::new(Text::from(text))
            .wrap(Wrap { trim: false })
            .block(Block::default().borders(Borders::ALL).title(title)),
        area,
    );
}

fn gauge(f: &mut Frame, app: &App, area: Rect) {
    let color = match app.phase {
        Phase::Idle => Color::DarkGray,
        Phase::Analyzing => Color::Yellow,
        Phase::Muxing => ACCENT,
    };
    let label = if app.phase == Phase::Idle {
        if app.stage.is_empty() { "idle".to_string() } else { app.stage.clone() }
    } else {
        format!("{}  {:.0}%   (Esc cancels)", app.stage, app.fraction * 100.0)
    };
    let ratio = if app.phase == Phase::Idle && app.stage.is_empty() { 0.0 } else { app.fraction.clamp(0.0, 1.0) };
    f.render_widget(
        Gauge::default()
            .block(Block::default().borders(Borders::ALL))
            .gauge_style(Style::new().fg(color))
            .ratio(ratio)
            .label(label),
        area,
    );
}

fn log(f: &mut Frame, app: &App, area: Rect) {
    let h = area.height.saturating_sub(2) as usize;
    let lines: Vec<Line> = app.log[app.log.len().saturating_sub(h)..]
        .iter()
        .map(|(k, s)| {
            let style = match k {
                LogKind::Normal => Style::new(),
                LogKind::Dim => DIM,
                LogKind::Good => Style::new().fg(Color::Green),
                LogKind::Warn => Style::new().fg(Color::Yellow),
                LogKind::Bad => Style::new().fg(Color::Red),
            };
            Line::styled(s.clone(), style)
        })
        .collect();
    f.render_widget(Paragraph::new(lines).block(Block::default().borders(Borders::ALL).title(" log ")), area);
}

fn keys(f: &mut Frame, app: &App, area: Rect) {
    let k = |key: &str, what: &str| {
        vec![
            Span::styled(format!(" {key} "), Style::new().fg(Color::Black).bg(Color::Gray)),
            Span::raw(format!(" {what}  ")),
        ]
    };
    let mut spans = vec![];
    if app.busy() {
        spans.extend(k("Esc", "cancel"));
    } else {
        spans.extend(k("F5", "analyze"));
        spans.extend(k("F6", "mux"));
    }
    spans.extend(k("F2", "browse"));
    spans.extend(k("Tab", "next field"));
    spans.extend(k("F3", "chart"));
    spans.extend(k("F1", "help"));
    spans.extend(k("^Q", "quit"));
    f.render_widget(Paragraph::new(Line::from(spans)), area);
}

fn centered(area: Rect, w: u16, h: u16) -> Rect {
    let w = w.min(area.width.saturating_sub(2));
    let h = h.min(area.height.saturating_sub(2));
    Rect { x: area.x + (area.width - w) / 2, y: area.y + (area.height - h) / 2, width: w, height: h }
}

fn picker(f: &mut Frame, app: &mut App) {
    let Some(Popup::Picker(p)) = &mut app.popup else { return };
    let area = centered(f.area(), 100, 30);
    f.render_widget(Clear, area);
    let what = match p.field {
        Field::Target => "target",
        Field::Donor => "donor",
        _ => "output folder",
    };
    let items: Vec<ListItem> = p
        .entries
        .iter()
        .map(|e| {
            if e.dir {
                ListItem::new(Line::styled(format!("{}/", e.name), Style::new().fg(ACCENT)))
            } else if e.size > 0 {
                ListItem::new(Line::from(vec![
                    Span::raw(e.name.clone()),
                    Span::styled(format!("  {}", human_size(e.size)), DIM),
                ]))
            } else {
                ListItem::new(Line::styled(e.name.clone(), Style::new().fg(Color::Green)))
            }
        })
        .collect();
    let title = format!(" pick {what}: {} ", p.dir.display());
    let mut block = Block::default()
        .borders(Borders::ALL)
        .title(title)
        .title_bottom(" Enter open/choose · Backspace up · Esc close ");
    if let Some(e) = &p.error {
        block = block.title_bottom(Line::styled(format!(" {e} "), Style::new().fg(Color::Red)));
    }
    let list =
        List::new(items).block(block).highlight_style(Style::new().bg(Color::DarkGray).bold()).highlight_symbol("▸ ");
    f.render_stateful_widget(list, area, &mut p.state);
}

fn confirm(f: &mut Frame, app: &App, overwrite: bool) {
    let Some(Ok(plan)) = &app.plan else { return };
    let area = centered(f.area(), 80, 12);
    f.render_widget(Clear, area);
    let mut lines = vec![
        Line::from(format!("Write {}", plan.output.display())).bold(),
        Line::from(match plan.donors.first() {
            Some(d) => format!(
                "speed {}, {} segment(s), codec {:?}",
                d.speed.describe(),
                d.segments.len(),
                d.audio.first().map(|a| a.codec)
            ),
            None => String::new(),
        }),
        Line::from("The video is copied, not re-encoded. The result is verified and"),
        Line::from("only kept if it passes."),
        Line::from(""),
    ];
    if overwrite {
        lines.push(Line::styled("The output exists and will be overwritten.", Style::new().fg(Color::Yellow).bold()));
    }
    lines.push(Line::from(vec![
        Span::styled(" y ", Style::new().fg(Color::Black).bg(Color::Green)),
        Span::raw(" mux    "),
        Span::styled(" any other key ", Style::new().fg(Color::Black).bg(Color::Gray)),
        Span::raw(" back"),
    ]));
    f.render_widget(
        Paragraph::new(lines).wrap(Wrap { trim: true }).block(Block::default().borders(Borders::ALL).title(" mux? ")),
        area,
    );
}

fn help(f: &mut Frame) {
    let area = centered(f.area(), 76, 22);
    f.render_widget(Clear, area);
    let lines = vec![
        Line::from("Fields").bold(),
        Line::from("  Tab / Shift+Tab, ↑/↓   move between fields"),
        Line::from("  type, Backspace, ^U    edit text fields (path fields: Enter on empty browses)"),
        Line::from("  F2                     browse for the focused file field"),
        Line::from("  Enter / Space / ◂ ▸    toggle or cycle (codec, default track, single offset)"),
        Line::from(""),
        Line::from("Actions").bold(),
        Line::from("  F5   analyze: speed, offset and edit steps (read-only)"),
        Line::from("  F6   mux + verify (asks first)"),
        Line::from("  F3   chart: deviation from one offset (ms) / raw offset curve (s)"),
        Line::from("  Esc  cancel the running step (ffmpeg stopped, partial file deleted)"),
        Line::from("  ^Q   quit"),
        Line::from(""),
        Line::from("Options").bold(),
        Line::from("  Codec auto copies the dub when nothing must change, else FLAC."),
        Line::from("  Nudge shifts the dub by hand on top of the measurement."),
        Line::from("  Single offset ignores detected edit steps."),
        Line::from(""),
        Line::styled("any key closes", DIM),
    ];
    f.render_widget(Paragraph::new(lines).block(Block::default().borders(Borders::ALL).title(" help ")), area);
}
