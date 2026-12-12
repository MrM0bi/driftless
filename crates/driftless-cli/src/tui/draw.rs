//! Drawing: header with the step strip, the step panel, the playhead strip, the timeline (target
//! audio, one lane per donor, the drift viewer in braille), the footer with key chips, and popups.
//! Every clickable thing is recorded in `app.hits` as it is drawn.

use super::panel::{self, Item};
use super::theme::{self, bold, fg};
use super::{App, Hit, Popup};
use driftless_core::batch::{Match, Status};
use driftless_core::report::hms;
use driftless_core::session::{self, Drift, Mode, Phase, Step};
use driftless_core::verify::Verdict;
use ratatui::Frame;
use ratatui::buffer::Buffer;
use ratatui::crossterm::event::KeyCode;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Clear, Paragraph, Wrap};

pub const MIN_W: u16 = 100;
pub const MIN_H: u16 = 28;

pub fn draw(f: &mut Frame, app: &mut App) {
    let area = f.area();
    app.hits.clear();
    let buf = f.buffer_mut();
    fill(buf, area, theme::BG);
    if area.width < MIN_W || area.height < MIN_H {
        let msg = format!(
            "driftless needs a terminal of at least {MIN_W}×{MIN_H} (this one is {}×{}).",
            area.width, area.height
        );
        Paragraph::new(msg).style(fg(theme::TEXT)).wrap(Wrap { trim: true }).render_ref(area, buf);
        return;
    }
    let pw = ((area.width as f32 * 0.36) as u16).clamp(46, 64);
    header(buf, app, Rect::new(0, 0, area.width, 1));
    hline(buf, 0, 1, area.width, Some(pw));
    let body = Rect::new(0, 2, area.width, area.height - 4);
    fill(buf, Rect::new(0, body.y, pw, body.height), theme::PANEL);
    for y in body.y..body.bottom() {
        put(buf, pw, y, "│", fg(theme::LINE));
    }
    panel(buf, app, Rect::new(1, body.y, pw - 2, body.height));
    let right = Rect::new(pw + 1, body.y, area.width - pw - 1, body.height);
    if app.s.mode == Mode::Batch {
        pair_detail(buf, app, right);
    } else {
        let strip_h = strip(buf, app, right);
        hline(buf, right.x, right.y + strip_h, right.width, None);
        timeline(buf, app, Rect::new(right.x, right.y + strip_h + 1, right.width, right.height - strip_h - 1));
    }
    let fy = area.height - 2;
    let mut b = String::new();
    b.push_str(&"─".repeat(area.width as usize));
    put(buf, 0, fy, &b, fg(theme::LINE));
    put(buf, pw, fy, "┴", fg(theme::LINE));
    footer(buf, app, Rect::new(0, area.height - 1, area.width, 1));
    popup(f, app);
}

trait RenderRef {
    fn render_ref(self, area: Rect, buf: &mut Buffer);
}

impl RenderRef for Paragraph<'_> {
    fn render_ref(self, area: Rect, buf: &mut Buffer) {
        ratatui::widgets::Widget::render(self, area, buf);
    }
}

fn fill(buf: &mut Buffer, r: Rect, c: Color) {
    buf.set_style(r, Style::new().bg(c));
}

fn put(buf: &mut Buffer, x: u16, y: u16, s: &str, st: Style) -> u16 {
    let a = buf.area;
    if y >= a.bottom() || x >= a.right() {
        return x;
    }
    let (nx, _) = buf.set_stringn(x, y, s, (a.right() - x) as usize, st);
    nx
}

fn hline(buf: &mut Buffer, x: u16, y: u16, w: u16, tee: Option<u16>) {
    put(buf, x, y, &"─".repeat(w as usize), fg(theme::LINE));
    if let Some(t) = tee {
        put(buf, t, y, "┬", fg(theme::LINE));
    }
}

fn span_w(s: &str) -> u16 {
    Span::raw(s).width() as u16
}

// ---- header and footer -------------------------------------------------------------------------

fn header(buf: &mut Buffer, app: &mut App, r: Rect) {
    fill(buf, r, theme::BAR);
    let mut x = put(buf, 1, r.y, "driftless", bold(theme::TEXT)) + 2;
    // Mode switch: one film or a batch of folders (F7).
    let x0 = x;
    for (mode, name) in [(Mode::Single, " Single "), (Mode::Batch, " Batch ")] {
        let st = if app.s.mode == mode { theme::primary() } else { theme::chip() };
        x = put(buf, x, r.y, name, st);
    }
    app.hits.push((Rect::new(x0, r.y, x - x0, 1), Hit::Key(KeyCode::F(7))));
    x += 3;
    let steps = if app.s.mode == Mode::Batch {
        vec![]
    } else {
        vec![
            (Step::Sources, "Sources", KeyCode::F(2)),
            (Step::Analysis, "Analysis", KeyCode::F(3)),
            (Step::Output, "Output and verify", KeyCode::F(4)),
        ]
    };
    for (k, (step, name, key)) in steps.into_iter().enumerate() {
        let cur = app.s.step == step;
        let done =
            !cur && app.reachable(step) && step < app.s.step || (!cur && step == Step::Sources && app.s.analyzed());
        let (mark, mc) = if done {
            ("✓".to_string(), theme::GOOD)
        } else {
            (char::from_u32(0x2460 + k as u32).unwrap().to_string(), if cur { theme::ACCENT } else { theme::FAINT })
        };
        let x0 = x;
        x = put(buf, x, r.y, &mark, fg(mc)) + 1;
        let st = if cur {
            bold(theme::TEXT)
        } else if app.reachable(step) {
            fg(theme::TEXT_2)
        } else {
            fg(theme::FAINT)
        };
        x = put(buf, x, r.y, name, st);
        app.hits.push((Rect::new(x0, r.y, x - x0, 1), Hit::Key(key)));
        if k < 2 {
            x = put(buf, x + 1, r.y, "──", fg(theme::LINE)) + 1;
        }
    }
    // Right: progress while working, else the status.
    let status: Vec<(String, Style)> = if app.s.busy() {
        let what = match app.s.phase {
            Phase::Analyzing => "Analyzing",
            Phase::Batch => "Queue",
            _ => "Muxing",
        };
        let f = app.s.fraction.clamp(0.0, 1.0);
        let n = 16usize;
        let done = (f * n as f64).round() as usize;
        let el = app.s.job_start.map(|t| hms(t.elapsed().as_secs_f64())).unwrap_or_default();
        let stage: String = app.s.stage.chars().take(36).collect();
        vec![
            (format!("{what} "), bold(theme::TEXT)),
            ("█".repeat(done), fg(theme::ACCENT)),
            ("░".repeat(n - done), fg(theme::LINE)),
            (format!(" {:>3.0} %  ", f * 100.0), fg(theme::TEXT_2)),
            (format!("{stage}  "), fg(theme::MUTED)),
            (el, fg(theme::FAINT)),
        ]
    } else if app.s.mode == Mode::Batch {
        let (waiting, done) = app.s.folders.counts();
        let n = waiting + done;
        let mut v = vec![(format!("{n} pair{} · {done} done", if n == 1 { "" } else { "s" }), fg(theme::MUTED))];
        if let Some((_, d)) = &app.s.last_job {
            v.push((format!("  took {}", short_dur(d.as_secs_f64())), fg(theme::FAINT)));
        }
        v
    } else if let Some(res) = &app.s.result {
        let c = match res.verdict {
            Verdict::Pass => theme::GOOD,
            Verdict::Unverified => theme::WARN,
            Verdict::Fail => theme::BAD,
        };
        let mut v = vec![(
            format!(" {} ", res.verdict.word()),
            Style::new().fg(theme::ON_ACCENT).bg(c).add_modifier(Modifier::BOLD),
        )];
        for t in &res.verification.tracks {
            v.push((format!("  {}", t.label), fg(theme::TEXT_2)));
        }
        if let Some((_, d)) = &app.s.last_job {
            v.push((format!("  took {}", short_dur(d.as_secs_f64())), fg(theme::FAINT)));
        }
        v
    } else if app.s.analyzed() {
        let mut v = vec![];
        for i in app.analyzed_donors() {
            let a = app.s.donors[i].analysis.as_ref().unwrap();
            v.push((format!("D{} ", i + 1), bold(theme::donor(i))));
            let sp = a.speed.exact.map(|r| r.to_string()).unwrap_or_else(|| format!("{:.5}", a.speed.factor));
            v.push((format!("{sp} · {} seg  ", a.segments.len()), fg(theme::TEXT_2)));
        }
        let n = app.s.checks().len();
        if n > 0 {
            v.push((format!("◆ {n} to check  "), fg(theme::WARN)));
        }
        if let Some((_, d)) = &app.s.last_job {
            v.push((format!("took {}", short_dur(d.as_secs_f64())), fg(theme::FAINT)));
        }
        v
    } else {
        let n = app.s.donors.len();
        let files = n + app.s.target.is_some() as usize;
        vec![(format!("{files} file(s) · {n} donor(s)"), fg(theme::MUTED))]
    };
    let w: u16 = status.iter().map(|s| span_w(&s.0)).sum();
    let mut sx = r.right().saturating_sub(w + 1).max(x + 2);
    for (t, st) in status {
        sx = put(buf, sx, r.y, &t, st);
    }
}

fn short_dur(s: f64) -> String {
    if s < 60.0 { format!("{s:.0} s") } else { format!("{}:{:02}", (s / 60.0) as u64, (s % 60.0) as u64) }
}

fn footer(buf: &mut Buffer, app: &mut App, r: Rect) {
    let folders = app.s.mode == Mode::Batch;
    let keys: Vec<(&str, &str, KeyCode)> = match (app.s.busy(), app.s.step) {
        (false, _) if folders => vec![
            ("↑↓", "move", KeyCode::Down),
            ("a", "add folder", KeyCode::Char('a')),
            ("Del", "remove", KeyCode::Delete),
            ("Space", "change", KeyCode::Char(' ')),
            ("F6", "run queue", KeyCode::F(6)),
            ("F7", "single", KeyCode::F(7)),
            ("?", "help", KeyCode::Char('?')),
            ("q", "quit", KeyCode::Char('q')),
        ],
        (true, _) if folders => {
            vec![("Esc", "cancel", KeyCode::Esc), ("F8", "log", KeyCode::F(8)), ("q", "quit", KeyCode::Char('q'))]
        }
        (true, _) => vec![
            ("Esc", "cancel", KeyCode::Esc),
            ("←→", "5 s", KeyCode::Right),
            ("F8", "log", KeyCode::F(8)),
            ("q", "quit", KeyCode::Char('q')),
        ],
        (_, Step::Sources) => vec![
            ("↑↓", "move", KeyCode::Down),
            ("Space", "tick", KeyCode::Char(' ')),
            ("m", "analysis track", KeyCode::Char('m')),
            ("a", "add file", KeyCode::Char('a')),
            ("Del", "remove", KeyCode::Delete),
            ("F5", "analyze", KeyCode::F(5)),
            ("F7", "batch", KeyCode::F(7)),
            ("?", "help", KeyCode::Char('?')),
            ("q", "quit", KeyCode::Char('q')),
        ],
        (_, Step::Analysis) => vec![
            ("↑↓", "move", KeyCode::Down),
            ("Enter", "go to spot", KeyCode::Enter),
            ("←→", "5 s", KeyCode::Right),
            ("[ ]", "spot", KeyCode::Char(']')),
            ("- +", "nudge", KeyCode::Char('+')),
            ("s", "whole/segment", KeyCode::Char('s')),
            ("z x", "zoom", KeyCode::Char('z')),
            ("F4", "output", KeyCode::F(4)),
            ("?", "help", KeyCode::Char('?')),
        ],
        (_, Step::Output) => vec![
            ("↑↓", "move", KeyCode::Down),
            ("Space", "default", KeyCode::Char(' ')),
            ("l", "language", KeyCode::Char('l')),
            ("t", "title", KeyCode::Char('t')),
            ("Shift ↑↓", "reorder", KeyCode::Char('K')),
            ("o", "options", KeyCode::Char('o')),
            ("F6", "mux + verify", KeyCode::F(6)),
            ("?", "help", KeyCode::Char('?')),
            ("q", "quit", KeyCode::Char('q')),
        ],
    };
    let keys = if app.edit.is_some() {
        vec![("Enter", "done", KeyCode::Enter), ("Esc", "cancel", KeyCode::Esc), ("Ctrl+U", "clear", KeyCode::Null)]
    } else {
        keys
    };
    let mut x = 1;
    for (k, label, code) in keys {
        let x0 = x;
        x = put(buf, x, r.y, &format!(" {k} "), theme::chip());
        x = put(buf, x + 1, r.y, label, fg(theme::MUTED));
        if code != KeyCode::Null {
            app.hits.push((Rect::new(x0, r.y, x - x0, 1), Hit::Key(code)));
        }
        x += 2;
    }
    if let Some((t, _)) = &app.toast {
        let w = span_w(t);
        let tx = r.right().saturating_sub(w + 2).max(x);
        put(buf, tx, r.y, t, fg(theme::WARN_TEXT));
    }
}

// ---- panel ---------------------------------------------------------------------------------------

fn panel(buf: &mut Buffer, app: &mut App, r: Rect) {
    app.rows = panel::build(app, r.width);
    app.settle_cursor();
    let cur = app.current();
    // Row of the cursor: keep it in view (with a row of context).
    let nav: Vec<(usize, Item)> = app
        .rows
        .iter()
        .enumerate()
        .flat_map(|(k, row)| row.sels.iter().filter(|s| s.nav).map(move |s| (k, s.item.clone())))
        .collect();
    let h = r.height as usize;
    let max_scroll = app.rows.len().saturating_sub(h);
    if let Some((row, _)) = nav.get(app.cursor) {
        if app.follow {
            if *row < app.scroll + 1 {
                app.scroll = row.saturating_sub(1);
            } else if *row + 2 > app.scroll + h {
                app.scroll = (*row + 2).saturating_sub(h);
            }
        }
    }
    app.scroll = app.scroll.min(max_scroll);
    for (k, row) in app.rows.iter().enumerate().skip(app.scroll).take(h) {
        let y = r.y + (k - app.scroll) as u16;
        if let Some((a, b, c)) = row.bg {
            fill(buf, Rect::new(r.x + a, y, b.saturating_sub(a), 1), c);
        }
        let mut x = r.x;
        for sp in &row.spans {
            x = put(buf, x, y, &sp.content, sp.style);
        }
        for s in &row.sels {
            let rect = Rect::new(r.x + s.x0, y, s.x1.saturating_sub(s.x0), 1);
            if Some(&s.item) == cur.as_ref() && (s.nav || s.key.is_none()) {
                buf.set_style(rect, Style::new().bg(theme::SELECT));
            }
            let idx = nav.iter().position(|n| n.1 == s.item);
            if let Some(idx) = idx {
                app.hits.push((rect, Hit::Row(idx, s.key)));
            }
        }
    }
    // Scroll hints.
    if app.scroll > 0 {
        put(buf, r.right().saturating_sub(2), r.y, "▲", fg(theme::FAINT));
    }
    if app.scroll < max_scroll {
        put(buf, r.right().saturating_sub(2), r.bottom() - 1, "▼", fg(theme::FAINT));
    }
}

// ---- pair detail (batch mode) --------------------------------------------------------------------

/// A row's status word and its style (as in the GUI's badges).
pub fn status_word(row: &session::BatchRow) -> (&'static str, Style) {
    let solid = |c: Color| Style::new().fg(theme::ON_ACCENT).bg(c).add_modifier(Modifier::BOLD);
    match row.state.outcome() {
        _ if !row.paired() => ("unpaired", Style::new().fg(theme::WARN_TEXT).bg(theme::WARN_BG)),
        None if row.state.running() => ("running", theme::primary()),
        None => ("waiting", theme::chip()),
        Some(o) => match o.status {
            Status::Pass => ("PASS", solid(theme::GOOD)),
            Status::Unverified => ("UNVERIFIED", solid(theme::WARN)),
            Status::Fail => ("FAIL", solid(theme::BAD)),
            Status::Error => ("error", Style::new().fg(theme::BAD).bg(theme::BAD_BG)),
            Status::Skip => ("skipped", theme::chip()),
            Status::Unpaired => ("unpaired", Style::new().fg(theme::WARN_TEXT).bg(theme::WARN_BG)),
            Status::WouldMux => ("planned", theme::chip()),
        },
    }
}

fn cut(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        format!("{}…", s.chars().take(n.saturating_sub(1)).collect::<String>())
    }
}

/// The selected pair (the cursor's, else the running one, else the first): its donors and how they
/// were matched, what became of it, and after a mux the drift graph per donor, before and after.
fn pair_detail(buf: &mut Buffer, app: &mut App, r: Rect) {
    let r = Rect::new(r.x + 1, r.y, r.width.saturating_sub(2), r.height);
    let f = &app.s.folders;
    if f.rows.is_empty() {
        let text = match (&f.targets, f.donors.is_empty()) {
            (None, _) => "Choose a target folder and a donor folder (a); the pairs appear on the left.",
            (Some(_), true) => "Add a donor folder (a) to pair the targets.",
            (Some(_), false) => "No media files in the target folder yet. Add them, then Pair again.",
        };
        put(buf, r.x, r.y + 1, text, fg(theme::FAINT));
        return;
    }
    let Some(k) = app.selected_pair() else { return };
    let row = &f.rows[k];
    let w = r.width as usize;
    let (word, st) = status_word(row);
    let x = put(buf, r.x, r.y, &format!(" {word} "), st);
    put(buf, x + 1, r.y, &cut(&row.name(), w.saturating_sub(12)), bold(theme::TEXT));
    let mut y = r.y + 2;
    for (i, slot) in row.donors.iter().enumerate() {
        let x = put(buf, r.x, y, &format!("D{} ", i + 1), bold(theme::donor(i)));
        match slot {
            Ok((p, m)) => {
                let x = put(buf, x, y, &cut(&driftless_core::report::name(p), w.saturating_sub(24)), fg(theme::TEXT_2));
                let (note, c) = match m {
                    Match::Similar => ("similar title: check it", theme::WARN_TEXT),
                    other => (other.word(), theme::FAINT),
                };
                put(buf, x + 2, y, note, fg(c));
            }
            Err(e) => {
                put(buf, x, y, &cut(e, w.saturating_sub(4)), fg(theme::WARN_TEXT));
            }
        }
        y += 1;
    }
    if !row.donors.is_empty() && !app.s.busy() {
        put(buf, r.x, y, "Enter on the pair chooses its files", fg(theme::FAINT));
        y += 1;
    }
    y += 1;
    if row.state.running() {
        let fr = app.s.fraction.clamp(0.0, 1.0);
        let done = (fr * 16.0).round() as usize;
        let mut bx = put(buf, r.x, y, &"█".repeat(done), fg(theme::ACCENT));
        bx = put(buf, bx, y, &"░".repeat(16 - done), fg(theme::LINE));
        put(buf, bx + 2, y, &cut(&app.s.stage, w.saturating_sub(20)), fg(theme::MUTED));
        y += 2;
    }
    let Some(o) = row.state.outcome() else { return };
    let c = match o.status {
        Status::Fail | Status::Error => theme::BAD,
        _ => theme::TEXT_2,
    };
    for l in panel::wrap(&o.detail, w).into_iter().take(3) {
        put(buf, r.x, y, &l, fg(c));
        y += 1;
    }
    if let (Some(out), Status::Pass | Status::Unverified) = (&o.output, o.status) {
        put(buf, r.x, y, &cut(&out.display().to_string(), w), fg(theme::FAINT));
        y += 1;
    }
    let Some(m) = &o.measured else { return };
    y += 1;
    let n = m.analyses.len().max(1) as u16;
    let room = r.bottom().saturating_sub(y);
    let each = room / n;
    if each < 5 {
        return;
    }
    for i in 0..m.analyses.len() {
        let Some(d) = session::outcome_drift(o, i) else { continue };
        let top = y + each * i as u16;
        put(buf, r.x, top, &format!("D{} drift, ms", i + 1), fg(theme::TEXT_2));
        let x = put(buf, r.x + 16, top, "⠿", fg(theme::GOOD));
        let x = put(buf, x + 1, top, "after mux  ", fg(theme::FAINT));
        let x = put(buf, x, top, "⠿", fg(theme::PROBE_DIM));
        put(buf, x + 1, top, "analysis", fg(theme::FAINT));
        let plot = Rect::new(r.x, top + 1, r.width, each.saturating_sub(2));
        let map = Map { x0: r.x + 7, w: r.width.saturating_sub(8), view: (0.0, m.duration) };
        let edges: Vec<f64> = m.analyses[i].segments.iter().skip(1).map(|s| s.start).collect();
        plot_drift(buf, &d, session::drift_range(&d, true), (0.0, m.duration), &map, plot, theme::donor(i), &edges);
    }
}

// ---- strip ---------------------------------------------------------------------------------------

/// The playhead strip where the GUI has its player. Returns its height.
fn strip(buf: &mut Buffer, app: &mut App, r: Rect) -> u16 {
    let dur = app.s.duration();
    let y = r.y;
    let x0 = r.x + 1;
    put(buf, x0, y, &format!("{} / {}", hms(app.playhead), hms(dur)), bold(theme::TEXT));
    // The spot to check under the playhead (within 15 s).
    let near = app
        .s
        .checks()
        .into_iter()
        .filter_map(|c| c.time.map(|t| (t, c)))
        .filter(|(t, _)| (app.playhead - t).abs() <= 15.0 || (app.playhead >= t - 12.0 && app.playhead <= *t))
        .min_by(|a, b| (a.0 - app.playhead).abs().total_cmp(&(b.0 - app.playhead).abs()));
    let chips_x = r.right().saturating_sub(37);
    if let Some((_, c)) = near {
        let st = if c.warn {
            Style::new().fg(theme::WARN_TEXT).bg(theme::WARN_BG)
        } else {
            Style::new().fg(theme::TEXT_2).bg(theme::RAISED)
        };
        let room = chips_x.saturating_sub(x0 + 22) as usize;
        let t = format!(" ◆ {} ", c.title);
        let t: String = if t.chars().count() > room {
            t.chars().take(room.saturating_sub(2)).collect::<String>() + "… "
        } else {
            t
        };
        put(buf, x0 + 20, y, &t, st);
    }
    let keys = [(" ‹ spot ", KeyCode::Char('[')), (" spot › ", KeyCode::Char(']'))];
    let mut kx = chips_x;
    for (k, code) in keys {
        let a = kx;
        kx = put(buf, kx, y, k, theme::chip());
        app.hits.push((Rect::new(a, y, kx - a, 1), Hit::Key(code)));
        kx += 1;
    }
    put(buf, kx + 1, y, "[ ] · ←→ 5 s · , . 1 s", fg(theme::FAINT));

    let ds = app.analyzed_donors();
    if ds.is_empty() {
        let msg = if app.s.phase == Phase::Analyzing {
            "Analyzing: the measurements appear in the drift viewer below as they come in."
        } else if app.s.target.is_none() {
            "Nothing to inspect yet: add the target and a donor on the left."
        } else {
            "Nothing to inspect yet: tick the donor tracks on the left and analyze (F5)."
        };
        put(buf, x0, y + 2, msg, fg(theme::FAINT));
        return 4;
    }
    let mut yy = y + 2;
    let focus = app.nudge_focus();
    for &i in &ds {
        let d = &app.s.donors[i];
        let a = d.analysis.as_ref().unwrap();
        let c = theme::donor(i);
        let mut x = put(buf, x0, yy, "●", fg(c)) + 1;
        let label = format!("D{}", i + 1);
        x = put(buf, x, yy, &label, bold(if focus.map(|f| f.0) == Some(i) { theme::TEXT } else { theme::TEXT_2 }));
        app.hits.push((Rect::new(x0, yy, x - x0, 1), Hit::FocusDonor(i)));
        let name: String = d.src.name().chars().take(18).collect();
        put(buf, x + 1, yy, &name, fg(theme::MUTED));
        let cx = x0 + 26;
        let what = app.s.describe_at(app.playhead).into_iter().find(|w| w.0 == i).map(|w| w.1);
        let k = a.segments.iter().rposition(|s| s.start <= app.playhead).unwrap_or(0);
        if let Some(sg) = a.segments.get(k) {
            let mut x = put(buf, cx, yy, &format!("segment {}/{}", k + 1, a.segments.len()), fg(theme::MUTED));
            x = put(buf, x + 2, yy, &format!("{}–{}", hms(sg.start), hms(sg.end)), fg(theme::FAINT));
            let off = app.s.donor_plan(i).map(|dp| dp.offset_at(app.playhead)).unwrap_or(sg.offset);
            let drift = (off - a.offset) * 1000.0;
            x = put(buf, x + 2, yy, &format!("{drift:+.0} ms"), fg(theme::TEXT));
            let tail = match (&app.s.result, what) {
                (Some(r), _) if r.pass => "verified".to_string(),
                (_, Some(w)) if w.starts_with("original") => "original audio fills".to_string(),
                _ => format!("{} measurements", sg.probes),
            };
            put(buf, x + 2, yy, &tail, fg(theme::FAINT));
        }
        yy += 1;
    }
    // Nudge row.
    yy += 1;
    if let Some((i, seg)) = focus {
        let d = &app.s.donors[i];
        let busy = app.s.busy();
        let mut x = put(buf, x0, yy, "Nudge", fg(theme::MUTED)) + 1;
        let a = x;
        x = put(buf, x, yy, &format!(" D{} ▾ ", i + 1), Style::new().fg(theme::donor(i)).bg(theme::RAISED));
        app.hits.push((Rect::new(a, yy, x - a, 1), Hit::Key(KeyCode::Char('d'))));
        x += 2;
        let has_seg = d.segment_at(app.playhead).is_some();
        let (w_st, s_st) = if seg.is_some() || (app.nudge_segment && has_seg) {
            (Style::new().fg(theme::MUTED).bg(theme::RAISED), theme::primary())
        } else {
            (theme::primary(), Style::new().fg(theme::MUTED).bg(theme::RAISED))
        };
        let a = x;
        x = put(buf, x, yy, " whole dub ", w_st);
        let seg_label = match d.segment_at(app.playhead) {
            Some(k) => format!(" segment {} ", k + 1),
            None => " segment ".to_string(),
        };
        x = put(buf, x, yy, &seg_label, if has_seg { s_st } else { Style::new().fg(theme::FAINT).bg(theme::RAISED) });
        app.hits.push((Rect::new(a, yy, x - a, 1), Hit::Key(KeyCode::Char('s'))));
        x += 2;
        let st = if busy { Style::new().fg(theme::FAINT).bg(theme::RAISED) } else { theme::chip() };
        let a = x;
        x = put(buf, x, yy, " −10 ", st);
        app.hits.push((Rect::new(a, yy, x - a, 1), Hit::Key(KeyCode::Char('-'))));
        let a = x + 1;
        x = put(
            buf,
            x + 1,
            yy,
            &format!(" {:+5.0} ms ", d.nudge_of(seg)),
            Style::new().fg(theme::TEXT).bg(theme::PANEL),
        );
        app.hits.push((Rect::new(a, yy, x - a, 1), Hit::Key(KeyCode::Char('0'))));
        let a = x + 1;
        x = put(buf, x + 1, yy, " +10 ", st);
        app.hits.push((Rect::new(a, yy, x - a, 1), Hit::Key(KeyCode::Char('+'))));
        put(buf, x + 2, yy, "- + nudge · 0 reset · s whole/segment · d donor", fg(theme::FAINT));
    }
    yy + 1 - y
}

// ---- timeline ------------------------------------------------------------------------------------

const LABEL_W: u16 = 16;
const BARS: [&str; 9] = [" ", "▁", "▂", "▃", "▄", "▅", "▆", "▇", "█"];

struct Map {
    x0: u16,
    w: u16,
    view: (f64, f64),
}

impl Map {
    fn col(&self, t: f64) -> Option<u16> {
        let span = self.view.1 - self.view.0;
        if span <= 0.0 || t < self.view.0 || t > self.view.1 {
            return None;
        }
        Some(self.x0 + (((t - self.view.0) / span) * self.w as f64).floor().min(self.w as f64 - 1.0) as u16)
    }
    /// Time range a column covers.
    fn range(&self, c: u16) -> (f64, f64) {
        let span = self.view.1 - self.view.0;
        let k = (c - self.x0) as f64;
        (self.view.0 + k / self.w as f64 * span, self.view.0 + (k + 1.0) / self.w as f64 * span)
    }
}

fn tick_step(span: f64, cols: f64) -> f64 {
    let want = span / (cols / 12.0).max(1.0);
    [1.0, 2.0, 5.0, 10.0, 15.0, 30.0, 60.0, 120.0, 300.0, 600.0, 900.0, 1200.0, 1800.0, 3600.0]
        .into_iter()
        .find(|s| *s >= want)
        .unwrap_or(7200.0)
}

fn label_t(t: f64, step: f64) -> String {
    let s = hms(t);
    if step >= 60.0 { s[..s.len() - 3].to_string() } else { s }
}

fn timeline(buf: &mut Buffer, app: &mut App, r: Rect) {
    let dur = app.s.duration();
    if app.view.1 <= app.view.0 && dur > 0.0 {
        app.view = (0.0, dur);
    }
    let y = r.y;
    let chips = [(" z x zoom ", KeyCode::Char('z')), (" w whole film ", KeyCode::Char('w'))];
    let cw: u16 = chips.iter().map(|c| span_w(c.0) + 1).sum();
    let chips_x = r.right().saturating_sub(cw);
    let mut cx = chips_x;
    for (t, code) in chips {
        let a = cx;
        cx = put(buf, cx, y, t, theme::chip()) + 1;
        app.hits.push((Rect::new(a, y, cx - 1 - a, 1), Hit::Key(code)));
    }
    // Title, range and legend, as far as they fit left of the chips.
    let legend: [(&str, Style); 9] = [
        ("TIMELINE", bold(theme::FAINT)),
        (&format!("{} – {}", hms(app.view.0), hms(app.view.1)), fg(theme::TEXT_2)),
        ("▮", fg(theme::donor(0))),
        ("dub plays", fg(theme::MUTED)),
        ("░", fg(theme::FILL)),
        ("original audio fills", fg(theme::MUTED)),
        ("◆", fg(theme::WARN)),
        ("check here", fg(theme::MUTED)),
        ("", Style::new()),
    ];
    let mut x = r.x + 1;
    for (k, (t, st)) in legend.iter().enumerate() {
        // A symbol goes only with its label.
        let need = span_w(t) + if matches!(k, 2 | 4 | 6) { span_w(legend[k + 1].0) + 1 } else { 0 };
        if t.is_empty() || x + need + 2 >= chips_x {
            break;
        }
        x = put(buf, x, y, t, *st) + if matches!(k, 2 | 4 | 6) { 1 } else { 2 };
    }

    let m = Map { x0: r.x + LABEL_W, w: r.width.saturating_sub(LABEL_W + 1), view: app.view };
    app.plot = Rect::new(m.x0, r.y + 1, m.w, r.height.saturating_sub(1));
    app.hits.push((app.plot, Hit::Timeline));
    if dur <= 0.0 || m.w < 10 {
        put(buf, m.x0, y + 3, "add the target to see its timeline", fg(theme::FAINT));
        return;
    }

    // Ruler and markers.
    let ry = y + 1;
    let span = app.view.1 - app.view.0;
    let step = tick_step(span, m.w as f64);
    let mut t = (app.view.0 / step).ceil() * step;
    while t <= app.view.1 {
        if let Some(c) = m.col(t) {
            if c + 6 < m.x0 + m.w {
                put(buf, c, ry, &label_t(t, step), fg(theme::FAINT));
            }
        }
        t += step;
    }
    put(buf, m.x0, ry + 1, &"─".repeat(m.w as usize), fg(theme::LINE));
    for c in app.s.checks() {
        if let Some(cc) = c.time.and_then(|t| m.col(t)) {
            put(buf, cc, ry + 1, "◆", fg(if c.warn { theme::WARN } else { theme::MUTED }));
        }
    }

    // Lanes.
    let ds = app.analyzed_donors();
    let lane_donors: Vec<usize> = if ds.is_empty() { app.s.active_donors() } else { ds.clone() };
    let mut ly = ry + 3;
    put(buf, r.x + 1, ly, "Target audio", fg(theme::TEXT_2));
    let tr = app.s.effective_target_ref().map(|k| format!("a{k}")).unwrap_or_default();
    put(buf, r.x + 1, ly + 1, &tr, fg(theme::FAINT));
    match &app.levels.target {
        Some(lv) => bars(buf, &m, ly, theme::LEVEL, |t0, t1| peak(lv, dur, t0, t1)),
        None => {
            let msg = if app.s.phase == Phase::Analyzing {
                "level appears after the analysis"
            } else if app.s.analyzed() {
                "loading the level…"
            } else {
                "level appears after the analysis"
            };
            put(buf, m.x0 + 1, ly + 1, msg, fg(theme::FAINT));
        }
    }
    ly += 3;
    let focus = app.nudge_focus();
    for &i in &lane_donors {
        if ly + 2 > r.bottom().saturating_sub(6) {
            break;
        }
        let c = theme::donor(i);
        let d = &app.s.donors[i];
        let a = put(buf, r.x + 1, ly, "●", fg(c)) + 1;
        let lx = put(buf, a, ly, &format!("D{}", i + 1), bold(c));
        let lang = d
            .analysis
            .as_ref()
            .and_then(|an| d.src.ok().and_then(|m| m.audio.get(an.dub.track)).and_then(|t| t.language.clone()))
            .unwrap_or_default();
        put(buf, lx + 1, ly, &lang, fg(theme::TEXT_2));
        let name: String = d.src.name().chars().take((LABEL_W - 3) as usize).collect();
        put(buf, r.x + 3, ly + 1, &name, fg(theme::FAINT));
        app.hits.push((Rect::new(r.x, ly, LABEL_W, 2), Hit::FocusDonor(i)));
        match (app.s.donor_plan(i), app.levels.donors.iter().find(|l| l.0 == i)) {
            (Some(dp), wave) => {
                let fill_on = dp.fill;
                for col in m.x0..m.x0 + m.w {
                    let (t0, t1) = m.range(col);
                    let mid = (t0 + t1) / 2.0;
                    if dp.gaps.iter().any(|g| mid >= g.start && mid < g.end || (g.start >= t0 && g.start < t1)) {
                        let st = fg(if fill_on { theme::FILL } else { theme::FAINT });
                        put(buf, col, ly, "░", st);
                        put(buf, col, ly + 1, "░", st);
                        continue;
                    }
                    let v = match wave {
                        Some((_, lv, ddur)) => {
                            let f = dp.speed.factor;
                            let d0 = (t0 - dp.offset_at(t0)) * f;
                            let d1 = (t1 - dp.offset_at(t1)) * f;
                            peak(lv, *ddur, d0.min(d1), d0.max(d1))
                        }
                        None => 0.35,
                    };
                    bar(buf, col, ly, v, c);
                }
                // Segment edges as splice marks; the nudged segment banded.
                if let Some(an) = &d.analysis {
                    if let Some((fi, Some(k))) = focus {
                        if fi == i {
                            if let Some(sg) = an.segments.get(k) {
                                let a = m.col(sg.start.max(app.view.0)).unwrap_or(m.x0);
                                let b = m.col(sg.end.min(app.view.1)).unwrap_or(m.x0 + m.w - 1);
                                buf.set_style(
                                    Rect::new(a, ly, b.saturating_sub(a) + 1, 2),
                                    Style::new().bg(theme::SELECT),
                                );
                            }
                        }
                    }
                    for sg in an.segments.iter().skip(1) {
                        if let Some(cc) = m.col(sg.start) {
                            put(buf, cc, ly, "╷", fg(theme::TEXT_2));
                            put(buf, cc, ly + 1, "│", fg(theme::TEXT_2));
                        }
                    }
                }
            }
            (None, _) => {
                put(buf, m.x0, ly, &"┄".repeat(m.w as usize), fg(theme::LINE));
                let msg = if app.s.phase == Phase::Analyzing { "analyzing…" } else { "not analyzed yet" };
                put(buf, m.x0 + 2, ly + 1, msg, fg(theme::FAINT));
            }
        }
        ly += 3;
    }

    // Drift viewer.
    let sy = ly;
    put(buf, r.x, sy, &"┄".repeat(r.width as usize), fg(theme::LINE));
    let fi = focus.map(|f| f.0).or(lane_donors.first().copied());
    let dh = r.bottom().saturating_sub(sy + 1);
    if let Some(i) = fi {
        drift(buf, app, &m, i, Rect::new(r.x, sy + 1, r.width, dh));
    } else {
        put(buf, m.x0 + 2, sy + 1 + dh / 2, "the measurements appear here during the analysis", fg(theme::FAINT));
    }

    // Playhead across ruler, lanes and drift viewer.
    if let Some(pc) = m.col(app.playhead) {
        put(buf, pc, ry + 1, "▼", fg(theme::PLAYHEAD));
        for yy in ry + 2..r.bottom() {
            if yy == sy {
                continue;
            }
            put(buf, pc, yy, "│", fg(theme::PLAYHEAD));
        }
    }
}

fn peak(lv: &[f32], dur: f64, t0: f64, t1: f64) -> f32 {
    if lv.is_empty() || dur <= 0.0 {
        return 0.0;
    }
    let n = lv.len() as f64;
    let a = ((t0 / dur) * n).floor().max(0.0) as usize;
    let b = (((t1 / dur) * n).ceil() as usize).min(lv.len());
    if a >= lv.len() {
        return 0.0;
    }
    lv[a..b.max(a + 1).min(lv.len())].iter().copied().fold(0.0, f32::max)
}

/// A two-row bar from the bottom (16 steps).
fn bar(buf: &mut Buffer, col: u16, y: u16, v: f32, c: Color) {
    let n = (v.clamp(0.0, 1.0) * 16.0).round() as usize;
    put(buf, col, y + 1, BARS[n.min(8)], fg(c));
    put(buf, col, y, BARS[n.saturating_sub(8)], fg(c));
}

fn bars(buf: &mut Buffer, m: &Map, y: u16, c: Color, v: impl Fn(f64, f64) -> f32) {
    for col in m.x0..m.x0 + m.w {
        let (t0, t1) = m.range(col);
        bar(buf, col, y, v(t0, t1), c);
    }
}

/// The drift viewer: per-probe deviation from one offset (braille dots), the planned levels in the
/// donor's colour with their labels, segment edges as dotted guides, a ms axis; after a mux the
/// verification in green over the dimmed analysis.
fn drift(buf: &mut Buffer, app: &mut App, m: &Map, i: usize, r: Rect) {
    let d = app.s.drift(i);
    let c = theme::donor(i);
    let title = if d.after.is_empty() { format!("Offsets D{}", i + 1) } else { format!("Verified D{}", i + 1) };
    put(buf, r.x + 1, r.y, &title, fg(theme::TEXT_2));
    put(buf, r.x + 1, r.y + 1, "drift, ms", fg(theme::FAINT));
    if !d.after.is_empty() {
        put(buf, r.x + 1, r.y + 3, "⠿", fg(theme::GOOD));
        put(buf, r.x + 3, r.y + 3, "after mux", fg(theme::FAINT));
        put(buf, r.x + 1, r.y + 4, "⠿", fg(theme::PROBE_DIM));
        put(buf, r.x + 3, r.y + 4, "analysis", fg(theme::FAINT));
    }
    if r.height < 3 {
        return;
    }
    if d.before.is_empty() && d.levels.is_empty() && d.after.is_empty() {
        put(buf, m.x0 + 2, r.y + r.height / 2, "the measurements appear here during the analysis", fg(theme::FAINT));
        return;
    }
    let edges: Vec<f64> = app
        .s
        .donors
        .get(i)
        .and_then(|x| x.analysis.as_ref())
        .map(|a| a.segments.iter().skip(1).map(|s| s.start).collect())
        .unwrap_or_default();
    plot_drift(buf, &d, app.s.drift_fit(i), app.view, m, r, c, &edges);
}

/// The drift viewer's plot: levels, analysis probes, verification probes (priority in that order),
/// the axis and the segment edges, in braille cells over `m`'s columns and `r`'s rows.
#[allow(clippy::too_many_arguments)]
fn plot_drift(
    buf: &mut Buffer,
    d: &Drift,
    (lo, hi): (f64, f64),
    view: (f64, f64),
    m: &Map,
    r: Rect,
    c: Color,
    edges: &[f64],
) {
    let (h, w) = (r.height as usize, m.w as usize);
    // Braille cells: 2 × 4 dots each; colour per cell by priority.
    let mut bits = vec![0u8; w * h];
    let mut prio = vec![0u8; w * h];
    let mut color = vec![Color::Reset; w * h];
    let span = view.1 - view.0;
    let mut dot = |t: f64, v: f64, col: Color, p: u8| {
        if t < view.0 || t > view.1 || span <= 0.0 {
            return;
        }
        let xd = (((t - view.0) / span) * (w * 2) as f64).floor() as isize;
        let yd = (((hi - v.clamp(lo, hi)) / (hi - lo)) * (h * 4) as f64).floor() as isize;
        if xd < 0 || yd < 0 || xd as usize >= w * 2 || yd as usize >= h * 4 {
            return;
        }
        let (cx, cy, dx, dy) = (xd as usize / 2, yd as usize / 4, xd as usize % 2, yd as usize % 4);
        let bit = if dx == 0 { [0x01, 0x02, 0x04, 0x40][dy] } else { [0x08, 0x10, 0x20, 0x80][dy] };
        let k = cy * w + cx;
        bits[k] |= bit;
        if p >= prio[k] {
            prio[k] = p;
            color[k] = col;
        }
    };
    let after = !d.after.is_empty();
    // Levels: a line across each segment (off-scale ones at the edge).
    for &(s0, s1, v0, v1) in &d.levels {
        let n = ((s1 - s0) / span * (w * 2) as f64).ceil().max(1.0) as usize;
        for k in 0..=n {
            let f = k as f64 / n as f64;
            dot(s0 + (s1 - s0) * f, v0 + (v1 - v0) * f, if after { theme::LEVEL } else { c }, 1);
        }
    }
    for &(t, v) in &d.before {
        dot(t, v, if after { theme::PROBE_DIM } else { theme::PROBE }, 2);
    }
    for &(t, v) in &d.after {
        dot(t, v, theme::GOOD, 3);
    }
    // Axis.
    let yrow = |v: f64| r.y + (((hi - v) / (hi - lo)) * h as f64).floor().clamp(0.0, h as f64 - 1.0) as u16;
    let st = [5.0, 10.0, 20.0, 25.0, 50.0, 100.0, 200.0, 250.0, 500.0, 1000.0, 2000.0, 5000.0]
        .into_iter()
        .find(|s| (hi - lo) / s <= (h as f64 / 3.0).clamp(2.0, 5.0))
        .unwrap_or(10000.0);
    for yy in r.y..r.bottom() {
        put(buf, m.x0 - 1, yy, "│", fg(theme::LINE));
    }
    let mut v = (lo / st).ceil() * st;
    while v <= hi {
        let yy = yrow(v);
        let label = if v == 0.0 { "0".to_string() } else { format!("{v:+.0}") };
        put(buf, m.x0 - 2 - span_w(&label), yy, &label, fg(if v == 0.0 { theme::TEXT_2 } else { theme::FAINT }));
        put(buf, m.x0 - 1, yy, "┤", fg(theme::LINE));
        if v == 0.0 {
            for col in 0..w {
                if bits[(yy - r.y) as usize * w + col] == 0 {
                    put(buf, m.x0 + col as u16, yy, "╌", fg(theme::LINE));
                }
            }
        }
        v += st;
    }
    for (k, b) in bits.iter().enumerate() {
        if *b != 0 {
            let ch = char::from_u32(0x2800 + *b as u32).unwrap().to_string();
            put(buf, m.x0 + (k % w) as u16, r.y + (k / w) as u16, &ch, fg(color[k]));
        }
    }
    // Segment edges as dotted guides where nothing is drawn.
    for &t in edges {
        if let Some(cc) = m.col(t) {
            let col = (cc - m.x0) as usize;
            for row in 0..h {
                if bits[row * w + col] == 0 {
                    put(buf, cc, r.y + row as u16, "┊", fg(theme::LINE));
                }
            }
        }
    }
    // Level labels above their line (or at the edge when off scale).
    for &(s0, s1, v0, v1) in &d.levels {
        let a = m.col(s0.max(view.0)).unwrap_or(m.x0);
        let b = m.col(s1.min(view.1)).unwrap_or(m.x0 + m.w - 1);
        if b <= a {
            continue;
        }
        let zero = |v: f64| if v.abs() < 0.5 { 0.0 } else { v };
        let (v0, v1) = (zero(v0), zero(v1));
        let v = v0.max(v1);
        let txt = if v0 != v1 {
            format!("{v0:+.0}→{v1:+.0} ms")
        } else if v.abs() >= 1000.0 {
            format!("{:+.1} s", v / 1000.0)
        } else {
            format!("{v:+.0} ms")
        };
        let (txt, yy) = if v > hi {
            (format!("↑ {txt}"), r.y)
        } else if v < lo {
            (format!("↓ {txt}"), r.bottom() - 1)
        } else {
            (txt, yrow(v).saturating_sub(1).max(r.y))
        };
        if (b - a) as usize > txt.chars().count() + 1 {
            put(buf, a + 1, yy, &txt, fg(if after { theme::MUTED } else { c }));
        }
    }
}

// ---- popups --------------------------------------------------------------------------------------

fn centered(area: Rect, w: u16, h: u16) -> Rect {
    let w = w.min(area.width.saturating_sub(4));
    let h = h.min(area.height.saturating_sub(2));
    Rect::new(area.x + (area.width - w) / 2, area.y + (area.height - h) / 2, w, h)
}

fn frame(f: &mut Frame, r: Rect, title: &str, c: Color) -> Rect {
    f.render_widget(Clear, r);
    let b = Block::new()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(fg(c))
        .title(Span::styled(format!(" {title} "), bold(theme::TEXT)))
        .style(Style::new().bg(theme::PANEL));
    let inner = b.inner(r);
    f.render_widget(b, r);
    inner
}

/// A popup's frame swallows clicks that hit no entry (the background closes it).
const INSIDE: usize = usize::MAX - 1;

fn popup(f: &mut Frame, app: &mut App) {
    let area = f.area();
    let Some(p) = &app.popup else { return };
    // Clicks outside a popup hit nothing underneath.
    let mut hits: Vec<(Rect, Hit)> = vec![];
    match p {
        Popup::Help => {
            let r = centered(area, 78, 30);
            app.hits.push((area, Hit::Popup(usize::MAX)));
            hits.push((r, Hit::Popup(INSIDE)));
            let inner = frame(f, r, "Keys", theme::ACCENT);
            let lines: Vec<Line> = HELP
                .iter()
                .map(|(k, v)| {
                    if v.is_empty() {
                        Line::from(Span::styled(*k, bold(theme::FAINT)))
                    } else {
                        Line::from(vec![
                            Span::styled(format!("{k:<14}"), fg(theme::TEXT)),
                            Span::styled(*v, fg(theme::MUTED)),
                        ])
                    }
                })
                .collect();
            f.render_widget(Paragraph::new(lines), inner);
        }
        Popup::Log => {
            let r = centered(area, area.width.saturating_sub(10), area.height.saturating_sub(6));
            app.hits.push((area, Hit::Popup(usize::MAX)));
            hits.push((r, Hit::Popup(INSIDE)));
            let inner = frame(f, r, "Log  (Esc closes)", theme::LINE);
            let n = inner.height as usize;
            let lines: Vec<Line> = app
                .s
                .log
                .iter()
                .rev()
                .take(n)
                .rev()
                .map(|(k, l)| {
                    use driftless_core::session::LogKind;
                    let c = match k {
                        LogKind::Normal => theme::TEXT_2,
                        LogKind::Dim => theme::FAINT,
                        LogKind::Good => theme::GOOD,
                        LogKind::Warn => theme::WARN_TEXT,
                        LogKind::Bad => theme::BAD,
                    };
                    Line::from(Span::styled(l.clone(), fg(c)))
                })
                .collect();
            f.render_widget(Paragraph::new(lines), inner);
        }
        Popup::Confirm => {
            let r = centered(area, 64, 8);
            app.hits.push((area, Hit::Popup(usize::MAX)));
            hits.push((r, Hit::Popup(INSIDE)));
            let inner = frame(f, r, "Replace the file?", theme::WARN);
            let name = app.s.plan_ok().map(|p| p.output.display().to_string()).unwrap_or_default();
            let t = vec![
                Line::from(Span::styled(name, fg(theme::TEXT))),
                Line::from(Span::styled("exists. It is replaced only if the new file verifies.", fg(theme::MUTED))),
            ];
            f.render_widget(Paragraph::new(t).wrap(Wrap { trim: true }), inner);
            let by = inner.bottom() - 1;
            let buf = f.buffer_mut();
            let a = inner.x;
            let x = put(buf, a, by, " Replace  y ", theme::primary());
            hits.push((Rect::new(a, by, x - a, 1), Hit::Popup(0)));
            let b = x + 2;
            let x = put(buf, b, by, " Keep it  Esc ", theme::chip());
            hits.push((Rect::new(b, by, x - b, 1), Hit::Popup(1)));
        }
        Popup::Pair { row, sel } => {
            let choices = app.pair_choices(*row);
            let title = app.s.folders.rows.get(*row).map(|r| r.name()).unwrap_or_default();
            let h = (choices.len() as u16 + 4).min(area.height.saturating_sub(4));
            let r = centered(area, 80, h);
            app.hits.push((area, Hit::Popup(usize::MAX)));
            hits.push((r, Hit::Popup(INSIDE)));
            let inner = frame(f, r, &format!("Donor files for {}", cut(&title, 50)), theme::ACCENT);
            let buf = f.buffer_mut();
            put(buf, inner.x, inner.y, "Enter chooses · Esc closes", fg(theme::FAINT));
            let rows = inner.height.saturating_sub(2) as usize;
            let top = sel.saturating_sub(rows.saturating_sub(1));
            for (k, (i, _, label)) in choices.iter().enumerate().skip(top).take(rows) {
                let y = inner.y + 2 + (k - top) as u16;
                let st = if k == *sel { Style::new().fg(theme::TEXT).bg(theme::SELECT) } else { fg(theme::TEXT_2) };
                let line = Rect::new(inner.x, y, inner.width, 1);
                buf.set_style(line, st);
                put(
                    buf,
                    inner.x + 1,
                    y,
                    &cut(label, inner.width as usize - 2),
                    st.fg(if k == *sel { theme::TEXT } else { theme::donor(*i) }),
                );
                hits.push((line, Hit::Popup(k)));
            }
        }
        Popup::Lang { filter, sel, track, .. } => {
            let r = centered(area, 44, 22);
            app.hits.push((area, Hit::Popup(usize::MAX)));
            hits.push((r, Hit::Popup(INSIDE)));
            let inner = frame(f, r, "Language", theme::ACCENT);
            let buf = f.buffer_mut();
            let x = put(buf, inner.x, inner.y, "Find: ", fg(theme::MUTED));
            put(buf, x, inner.y, &format!("{filter}▏"), Style::new().fg(theme::TEXT).bg(theme::SELECT));
            let all = App::lang_matches(filter, *track == driftless_core::plan::ALL_TRACKS);
            let rows = inner.height.saturating_sub(2) as usize;
            let top = sel.saturating_sub(rows.saturating_sub(1));
            for (k, (_, label)) in all.iter().enumerate().skip(top).take(rows) {
                let y = inner.y + 2 + (k - top) as u16;
                let st = if k == *sel { Style::new().fg(theme::TEXT).bg(theme::SELECT) } else { fg(theme::TEXT_2) };
                let row = Rect::new(inner.x, y, inner.width, 1);
                buf.set_style(row, st);
                put(buf, inner.x + 1, y, label, st);
                hits.push((row, Hit::Popup(k)));
            }
            if all.is_empty() {
                put(buf, inner.x + 1, inner.y + 2, "no language matches", fg(theme::FAINT));
            }
        }
        Popup::Picker(pk) => {
            let r = centered(area, 90, area.height.saturating_sub(6));
            app.hits.push((area, Hit::Popup(usize::MAX)));
            hits.push((r, Hit::Popup(INSIDE)));
            let inner = frame(f, r, pk.title(), theme::ACCENT);
            let buf = f.buffer_mut();
            put(buf, inner.x, inner.y, &pk.dir.display().to_string(), fg(theme::MUTED));
            let hint = if pk.filter.is_empty() {
                "type to find · Enter opens · ← up · Esc closes".to_string()
            } else {
                format!("find: {}▏", pk.filter)
            };
            put(buf, inner.x, inner.y + 1, &hint, fg(theme::FAINT));
            let rows = inner.height.saturating_sub(3) as usize;
            let shown = pk.shown();
            let sel = pk.selected();
            let top = pk.top(rows);
            for (k, e) in shown.iter().enumerate().skip(top).take(rows) {
                let y = inner.y + 3 + (k - top) as u16;
                let row = Rect::new(inner.x, y, inner.width, 1);
                let st = if k == sel {
                    Style::new().fg(theme::TEXT).bg(theme::SELECT)
                } else if e.dir {
                    fg(theme::ACCENT)
                } else {
                    fg(theme::TEXT_2)
                };
                buf.set_style(row, st);
                let name = if e.dir && e.name != ".." { format!("{}/", e.name) } else { e.name.clone() };
                put(buf, inner.x + 1, y, &name, st);
                if !e.dir && e.size > 0 {
                    let s = super::picker::human_size(e.size);
                    put(buf, inner.right().saturating_sub(span_w(&s) + 1), y, &s, fg(theme::FAINT));
                }
                hits.push((row, Hit::Popup(k)));
            }
            if let Some(e) = &pk.error {
                put(buf, inner.x, inner.bottom() - 1, e, fg(theme::BAD));
            }
        }
    }
    app.hits.extend(hits);
}

const HELP: &[(&str, &str)] = &[
    ("Everywhere", ""),
    ("F2 F3 F4", "steps: sources, analysis, output and verify"),
    ("F5 / F6", "analyze / mux + verify"),
    ("↑ ↓  Tab", "move between rows (PgUp PgDn Home End)"),
    ("Enter", "open, edit, go to a spot to check"),
    ("Space", "tick, toggle, choose the default track"),
    ("Esc", "cancel the running job, close a popup, stop editing"),
    ("F7", "single film, or a batch: folders paired and run as a queue"),
    ("F8  L", "log · q quit (cancels a running job first)"),
    ("", ""),
    ("Playhead and timeline", ""),
    ("← →", "5 s (Shift: 1 s) · , . 1 s"),
    ("[ ]", "previous / next spot to check"),
    ("z x w", "zoom in, out, whole film (around the playhead)"),
    ("d", "next donor in the strip and the drift viewer"),
    ("- + 0", "nudge what the strip shows 10 ms earlier / later, reset"),
    ("s", "the strip's nudge: whole dub or the segment at the playhead"),
    ("", ""),
    ("Sources and output", ""),
    ("a  Del", "add a file (or paste / drop paths) · remove a file"),
    ("m", "the analysis measures this audio track (again: automatic)"),
    ("l  t", "language, title of an output track · o more options"),
    ("Shift ↑ ↓", "move an output track up / down in the output (also K J)"),
    ("", ""),
    ("Mouse", ""),
    ("click", "rows, buttons, steps, key chips; in the timeline: playhead"),
    ("drag, wheel", "pan and zoom the timeline; the wheel scrolls the panel"),
];
