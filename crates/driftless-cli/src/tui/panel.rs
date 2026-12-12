//! The left panel: one step at a time, as rows of text. Rows carry the items the cursor walks over
//! (and the mouse clicks), so keyboard and mouse act on exactly what is shown.

use super::theme::{self, bold, fg};
use super::{App, EditTarget};
use driftless_core::fit::DriftMode;
use driftless_core::lang;
use driftless_core::plan::{ALL_TRACKS, Codec, Kind, Muxer, Source};
use driftless_core::probe::{AudioStream, MediaInfo, SubtitleStream};
use driftless_core::report::hms;
use driftless_core::session::{DefaultPick, Mode, Phase, Session, Step};
use driftless_core::verify::Verdict;
use ratatui::crossterm::event::KeyCode;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::Span;

/// What a row (or part of it) stands for.
#[derive(Clone, Debug, PartialEq)]
pub enum Item {
    /// A file card's header (`None`: the target). Del removes the file.
    File(Option<usize>),
    /// A track tick: (`None`: target / donor, kind, order).
    Track(Option<usize>, Kind, usize),
    AddFile,
    Act(Act),
    /// A donor's nudge: whole dub (`None`) or one segment.
    Nudge(usize, Option<usize>),
    /// Segment settings: of a donor (`Some`) or the defaults (`None`). - + change, 0 resets.
    Sensitivity(Option<usize>),
    /// Space cycles auto / off / always.
    Drift(Option<usize>),
    /// Open or close the analysis settings.
    AnalysisSettings,
    /// Advanced analysis numbers (- + change, 0 resets).
    Advanced(Adv),
    /// Open or close a donor's segment list.
    Segments(usize),
    Fill,
    /// Index into the session's checks.
    Check(usize),
    OutFile,
    /// An output track: (`None`: target / donor, kind, order).
    OutTrack(Option<usize>, Kind, usize),
    Codec,
    Muxer,
    Threshold,
    Strict,
    KeepFailed,
    DropChapters,
    DropAttachments,
    More,
    AllChecks,
    /// Folders mode: a chosen folder (`None`: the target folder). Del removes it.
    Folder(Option<usize>),
    AddFolder,
    /// Batch mode: where the outputs go (Enter chooses, Del resets to next to each target).
    OutDir,
    /// Batch mode: a row of the queue (Enter chooses its donor files).
    Pair(usize),
    /// Batch mode: a donor folder's dub language (l) and title (t, Enter); Del resets both.
    BatchNames(usize),
    /// Hide an optional installation notice (by check name).
    HideNotice(String),
}

/// The advanced analysis numbers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Adv {
    MinProbes,
    MinLength,
    MinConfidence,
    ProbeStep,
    ProbeWindow,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Act {
    Analyze,
    Cancel,
    Back,
    Next,
    Mux,
    OpenFolder,
    NextFilm,
    ChooseFolder,
    RunBatch,
    PairAgain,
    CreateLayout,
}

/// A clickable part of a row: `nav` parts are cursor stops; others act on `item` with `key`.
#[derive(Clone, Debug)]
pub struct Sel {
    pub x0: u16,
    pub x1: u16,
    pub item: Item,
    pub key: Option<KeyCode>,
    pub nav: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Row {
    pub spans: Vec<Span<'static>>,
    pub sels: Vec<Sel>,
    /// Background of the row's interior (warn cards, result card).
    pub bg: Option<(u16, u16, Color)>,
}

/// A piece of a row: text, and the key a click on it presses (`None`: not clickable by itself).
type Seg = (Span<'static>, Option<KeyCode>);

fn seg(s: impl Into<String>, st: Style) -> Seg {
    (Span::styled(s.into(), st), None)
}

fn keyed(s: impl Into<String>, st: Style, k: KeyCode) -> Seg {
    (Span::styled(s.into(), st), Some(k))
}

fn width(segs: &[Seg]) -> u16 {
    segs.iter().map(|s| s.0.width() as u16).sum()
}

/// Cut segments to `max` columns, ending in "…".
fn fit(mut segs: Vec<Seg>, max: u16) -> Vec<Seg> {
    while width(&segs) > max {
        let over = width(&segs) - max;
        let Some(last) = segs.last_mut() else { break };
        let w = last.0.width() as u16;
        if w <= over || w <= 1 {
            segs.pop();
            if width(&segs) < max {
                segs.push(seg("…", theme::fg(theme::FAINT)));
            }
            continue;
        }
        let keep = (w - over).saturating_sub(1) as usize;
        let text: String = last.0.content.chars().take(keep).collect();
        last.0 = Span::styled(format!("{text}…"), last.0.style);
    }
    segs
}

/// Word wrap to `w` columns.
pub fn wrap(text: &str, w: usize) -> Vec<String> {
    let mut lines = vec![];
    let mut cur = String::new();
    for word in text.split_whitespace() {
        if !cur.is_empty() && cur.chars().count() + 1 + word.chars().count() > w {
            lines.push(std::mem::take(&mut cur));
        }
        if !cur.is_empty() {
            cur.push(' ');
        }
        cur.push_str(word);
    }
    if !cur.is_empty() {
        lines.push(cur);
    }
    lines
}

struct P {
    rows: Vec<Row>,
    /// Panel width (columns).
    w: u16,
}

impl P {
    fn blank(&mut self) {
        self.rows.push(Row::default());
    }

    fn line(&mut self, segs: Vec<Seg>) {
        let segs = fit(segs, self.w);
        self.rows.push(Row { spans: segs.into_iter().map(|s| s.0).collect(), ..Row::default() });
    }

    fn para(&mut self, text: &str, st: Style) {
        for l in wrap(text, self.w as usize - 1) {
            self.line(vec![seg(l, st)]);
        }
    }

    fn heading(&mut self, text: &str) {
        self.line(vec![seg(text, bold(theme::TEXT))]);
    }

    fn section(&mut self, text: &str) {
        self.line(vec![seg(text.to_uppercase(), bold(theme::FAINT))]);
    }

    /// A full-width row with left and right parts; `item` is a cursor stop over the whole row.
    fn row(&mut self, left: Vec<Seg>, right: Vec<Seg>, item: Option<Item>) {
        let w = self.w;
        self.boxed_row(0, w, left, right, item, None);
    }

    /// A row between columns `x0` and `x1` (borders excluded), content from `x0 + 1`.
    fn boxed_row(
        &mut self,
        x0: u16,
        x1: u16,
        left: Vec<Seg>,
        right: Vec<Seg>,
        item: Option<Item>,
        border: Option<Color>,
    ) {
        let inner = x1 - x0;
        let pad = if border.is_some() { 2 } else { 0 };
        let cw = inner.saturating_sub(pad * 2);
        let rw = width(&right).min(cw);
        let left = fit(left, cw.saturating_sub(rw + if rw > 0 { 1 } else { 0 }));
        let mut spans: Vec<Span<'static>> = vec![];
        let mut sels = vec![];
        let mut x = x0;
        if let Some(c) = border {
            spans.push(Span::styled("│ ", fg(c)));
            x += 2;
        }
        for (sp, key) in left.iter() {
            let w = sp.width() as u16;
            if let (Some(k), Some(it)) = (key, &item) {
                sels.push(Sel { x0: x, x1: x + w, item: it.clone(), key: Some(*k), nav: false });
            }
            spans.push(sp.clone());
            x += w;
        }
        let gap = (x0 + pad + cw).saturating_sub(x + rw);
        spans.push(Span::raw(" ".repeat(gap as usize)));
        x += gap;
        for (sp, key) in right.iter() {
            let w = sp.width() as u16;
            if let (Some(k), Some(it)) = (key, &item) {
                sels.push(Sel { x0: x, x1: x + w, item: it.clone(), key: Some(*k), nav: false });
            }
            spans.push(sp.clone());
            x += w;
        }
        if let Some(c) = border {
            spans.push(Span::styled(" │", fg(c)));
        }
        if let Some(it) = item {
            let (a, b) = if border.is_some() { (x0 + 1, x1 - 1) } else { (x0, x1) };
            sels.insert(0, Sel { x0: a, x1: b, item: it, key: None, nav: true });
        }
        self.rows.push(Row { spans, sels, bg: None });
    }

    /// Several buttons on one row, each its own cursor stop; `right` ones are right-aligned.
    fn buttons(&mut self, left: Vec<(String, Style, Item)>, right: Vec<(String, Style, Item)>) {
        let mut spans = vec![];
        let mut sels = vec![];
        let mut x = 0u16;
        for (t, st, it) in left {
            let w = Span::raw(&t).width() as u16;
            sels.push(Sel { x0: x, x1: x + w, item: it, key: None, nav: true });
            spans.push(Span::styled(t, st));
            spans.push(Span::raw(" "));
            x += w + 1;
        }
        let rw: u16 = right.iter().map(|b| Span::raw(&b.0).width() as u16 + 1).sum::<u16>().saturating_sub(1);
        let gap = self.w.saturating_sub(x + rw);
        spans.push(Span::raw(" ".repeat(gap as usize)));
        x += gap;
        for (t, st, it) in right {
            let w = Span::raw(&t).width() as u16;
            sels.push(Sel { x0: x, x1: x + w, item: it, key: None, nav: true });
            spans.push(Span::styled(t, st));
            spans.push(Span::raw(" "));
            x += w + 1;
        }
        self.rows.push(Row { spans, sels, bg: None });
    }

    /// Top border of a card with a title (and an optional right part); the header row is `item`.
    fn card_top(&mut self, title: Vec<Seg>, right: Vec<Seg>, border: Color, item: Option<Item>) {
        let w = self.w;
        // The title wins: the right part (a folder) gets what is left, cut from its start.
        let tw_full = width(&title);
        let room = w.saturating_sub(tw_full + 10);
        let right: Vec<Seg> = match right.into_iter().next() {
            Some((sp, _)) if room >= 8 => {
                let t: Vec<char> = sp.content.chars().collect();
                let keep = room as usize;
                let text = if t.len() <= keep {
                    sp.content.to_string()
                } else {
                    format!("…{}", t[t.len() - keep + 1..].iter().collect::<String>())
                };
                vec![(Span::styled(text, sp.style), None)]
            }
            _ => vec![],
        };
        let rw = width(&right);
        let title = fit(title, w.saturating_sub(rw + 9));
        let tw = width(&title);
        let mut spans = vec![Span::styled("╭─ ", fg(border))];
        spans.extend(title.into_iter().map(|s| s.0));
        if rw > 0 {
            let fill = w.saturating_sub(3 + tw + 1 + 1 + rw + 3);
            spans.push(Span::styled(format!(" {} ", "─".repeat(fill as usize)), fg(border)));
            spans.extend(right.into_iter().map(|s| s.0));
            spans.push(Span::styled(" ─╮", fg(border)));
        } else {
            let fill = w.saturating_sub(3 + tw + 1 + 3);
            spans.push(Span::styled(format!(" {}──╮", "─".repeat(fill as usize)), fg(border)));
        }
        let sels = item.map(|it| vec![Sel { x0: 1, x1: w - 1, item: it, key: None, nav: true }]).unwrap_or_default();
        self.rows.push(Row { spans, sels, bg: None });
    }

    fn card_row(&mut self, left: Vec<Seg>, right: Vec<Seg>, item: Option<Item>, border: Color) {
        let w = self.w;
        self.boxed_row(0, w, left, right, item, Some(border));
    }

    fn card_text(&mut self, text: &str, st: Style, border: Color) {
        for l in wrap(text, self.w as usize - 4) {
            self.card_row(vec![seg(l, st)], vec![], None, border);
        }
    }

    fn card_bottom(&mut self, border: Color) {
        let w = self.w as usize;
        self.rows.push(Row {
            spans: vec![Span::styled(format!("╰{}╯", "─".repeat(w.saturating_sub(2))), fg(border))],
            ..Row::default()
        });
    }

    /// Give the last `n` rows a background inside the card.
    fn tint_last(&mut self, n: usize, c: Color) {
        let w = self.w;
        let len = self.rows.len();
        for r in &mut self.rows[len.saturating_sub(n)..] {
            r.bg = Some((1, w - 1, c));
        }
    }
}

// ---- text helpers (as in the GUI) -------------------------------------------------------------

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
    let what = format!("{} {}", codec_label(&a.codec), channels(a.channels));
    match (&a.language, guessed) {
        (Some(l), _) => (format!("{} · {what}", lang_name(Some(l))), false),
        (None, Some(g)) => (format!("{} · {what}", lang_name(Some(g))), true),
        (None, None) => (format!("Unknown language · {what}"), false),
    }
}

fn sub_text(s: &SubtitleStream) -> String {
    let forced = if s.forced { " (forced)" } else { "" };
    format!("{} subtitles{forced} · {}", lang_name(s.language.as_deref()), codec_label(&s.codec))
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

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// The title a track gets in the output when the user sets none.
pub fn planned_title(s: &Session, donor: Option<usize>, kind: Kind, track: usize) -> Option<String> {
    match donor {
        None => {
            let t = s.target_info()?;
            let renamed =
                s.plan_ok().and_then(|p| p.target_renames.iter().find(|r| r.kind == kind && r.order == track));
            renamed.and_then(|r| r.title.clone()).or_else(|| match kind {
                Kind::Audio => t.audio.get(track)?.title.clone(),
                Kind::Subtitle => t.subtitles.get(track)?.title.clone(),
            })
        }
        Some(i) => {
            let dp = s.donor_plan(i)?;
            match kind {
                Kind::Audio => dp.audio.iter().find(|a| a.track == track)?.title.clone(),
                Kind::Subtitle => dp.subs.iter().find(|x| x.track == track)?.title.clone(),
            }
        }
    }
}

/// A tick box.
fn tick(on: bool) -> Seg {
    seg(if on { "[x] " } else { "[ ] " }, fg(if on { theme::ACCENT } else { theme::FAINT }))
}

/// The value being typed, with a cursor.
fn editing(buf: &str) -> Seg {
    seg(format!("{buf}▏"), Style::new().fg(theme::TEXT).bg(theme::SELECT))
}

fn progress_card(p: &mut P, app: &App) {
    let b = theme::ACCENT;
    p.card_top(vec![seg("working", bold(theme::TEXT_2))], vec![], b, None);
    let stage = if app.s.stage.is_empty() { "starting…".to_string() } else { app.s.stage.clone() };
    p.card_text(&stage, fg(theme::TEXT), b);
    let cw = p.w as usize - 4;
    let f = app.s.fraction.clamp(0.0, 1.0);
    let done = (f * cw as f64).round() as usize;
    p.card_row(
        vec![seg("█".repeat(done), fg(theme::ACCENT)), seg("░".repeat(cw - done), fg(theme::LINE))],
        vec![],
        None,
        b,
    );
    let el = app.s.job_start.map(|t| hms(t.elapsed().as_secs_f64())).unwrap_or_default();
    p.card_row(
        vec![seg(format!("{:.0} % · {el}", f * 100.0), fg(theme::MUTED))],
        vec![keyed(" Cancel  Esc ", theme::chip(), KeyCode::Esc)],
        Some(Item::Act(Act::Cancel)),
        b,
    );
    p.card_bottom(b);
}

// ---- steps -----------------------------------------------------------------------------------

pub fn build(app: &App, w: u16) -> Vec<Row> {
    let mut p = P { rows: vec![], w };
    notices(&mut p, app);
    if app.s.mode == Mode::Batch {
        batch(&mut p, app);
        return p.rows;
    }
    match app.s.step {
        Step::Sources => sources(&mut p, app),
        Step::Analysis => analysis(&mut p, app),
        Step::Output => output(&mut p, app),
    }
    p.rows
}

/// `12 media files` for folder `k` (0: the target folder) as last read, and for the target folder
/// the earlier outputs left out.
fn media_count(s: &Session, k: usize) -> String {
    let mut t = s.folders.files.get(k).map(|&n| plural(n, "media file", "media files")).unwrap_or_default();
    let out = s.folders.outputs_left_out;
    if k == 0 && out > 0 {
        t.push_str(&format!(" · {} left out", plural(out, "earlier output", "earlier outputs")));
    }
    t
}

/// Batch mode: the folders (or, before any, the layout they need), the options every pair gets,
/// the run button and the pairs (the selected pair's detail is drawn on the right).
fn batch(p: &mut P, app: &App) {
    let s = &app.s;
    let f = &s.folders;
    let busy = s.busy();
    p.heading("Batch");
    p.para(
        "Pairs each target with one file per donor folder and runs the pairs one after another. Every pair \
         gets the automatic dub; targets that already have its language, or whose output exists, are skipped.",
        fg(theme::FAINT),
    );
    p.blank();
    match &f.targets {
        None => {
            let b = theme::LINE;
            p.card_top(vec![seg("FOLDER LAYOUT", bold(theme::TEXT_2))], vec![], b, None);
            p.card_text("Files pair by episode (S01E02, 1x02, E02, Episode 2) or by film title.", fg(theme::MUTED), b);
            let tree: [(&str, &str, Color, &str); 8] = [
                ("", "Show/", theme::TEXT_2, "any folder"),
                ("├─ ", "Targets/", theme::TEXT, "the releases you keep"),
                ("│  ├─ ", "Show.S01E01.2160p.mkv", theme::MUTED, ""),
                ("│  └─ ", "Show.S01E02.2160p.mkv", theme::MUTED, ""),
                ("├─ ", "Donors/", theme::donor(0), "one folder per dub"),
                ("│  ├─ ", "show e01 german.mp4", theme::MUTED, ""),
                ("│  └─ ", "show e02 german.mp4", theme::MUTED, ""),
                ("└─ ", "Output/", theme::TEXT_2, "the new files (optional)"),
            ];
            for (guide, name, c, note) in tree {
                p.card_row(
                    vec![seg(guide, fg(theme::LINE)), seg(name, fg(c))],
                    vec![seg(note, fg(theme::FAINT))],
                    None,
                    b,
                );
            }
            p.card_row(
                vec![seg("+ Create these folders…", bold(theme::ACCENT))],
                vec![seg("choose where", fg(theme::FAINT))],
                Some(Item::Act(Act::CreateLayout)),
                b,
            );
            p.card_row(
                vec![seg("+ Choose the target folder", bold(theme::ACCENT))],
                vec![seg("a", fg(theme::FAINT))],
                Some(Item::AddFolder),
                b,
            );
            p.card_bottom(b);
        }
        Some(d) => {
            let name = d.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let title = vec![seg("TARGETS ", bold(theme::TEXT_2)), seg(name, bold(theme::TEXT))];
            p.card_top(title, vec![], theme::LINE, Some(Item::Folder(None)));
            p.card_text(&d.display().to_string(), fg(theme::MUTED), theme::LINE);
            p.card_text(&media_count(s, 0), fg(theme::FAINT), theme::LINE);
            p.card_bottom(theme::LINE);
        }
    }
    for (i, d) in f.donors.iter().enumerate() {
        let c = theme::donor(i);
        let name = d.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let title = vec![seg(format!("DONORS D{} ", i + 1), bold(c)), seg(name, bold(theme::TEXT))];
        p.card_top(title, vec![], c, Some(Item::Folder(Some(i))));
        p.card_text(&d.display().to_string(), fg(theme::MUTED), c);
        p.card_text(&media_count(s, i + 1), fg(theme::FAINT), c);
        let n = f.names(i);
        let code = n.language.as_deref().and_then(lang::normalize).map(|l| l.bib).unwrap_or("auto");
        let title = match &app.edit {
            Some(e) if e.target == EditTarget::Title(Some(i), Kind::Audio, ALL_TRACKS) => editing(&e.buf),
            _ => match n.title {
                Some(x) => keyed(x, fg(theme::TEXT), KeyCode::Char('t')),
                None => keyed("automatic title", fg(theme::FAINT).add_modifier(Modifier::ITALIC), KeyCode::Char('t')),
            },
        };
        p.card_row(
            vec![
                seg("Dub ", fg(theme::MUTED)),
                keyed(format!("{code} "), fg(theme::TEXT_2), KeyCode::Char('l')),
                title,
            ],
            vec![seg(if busy { "" } else { "l lang · t title" }, fg(theme::FAINT))],
            Some(Item::BatchNames(i)),
            c,
        );
        p.card_bottom(c);
    }
    if f.targets.is_some() && !busy {
        let text = if f.donors.is_empty() {
            "+ Add a donor folder (the releases with the dub)"
        } else {
            "+ Add another donor folder"
        };
        p.row(vec![seg(text, bold(theme::ACCENT))], vec![seg("a", fg(theme::FAINT))], Some(Item::AddFolder));
    }
    if let Some(e) = &f.error {
        p.para(e, fg(theme::BAD));
    }

    p.blank();
    p.section("Output");
    let out = match &f.out_dir {
        Some(d) => short_dir(&d.display().to_string(), 40),
        None => "next to each target".into(),
    };
    p.row(
        vec![seg("Folder       ", fg(theme::MUTED)), seg(out, fg(theme::TEXT))],
        vec![seg(if f.out_dir.is_some() { "Enter · Del resets" } else { "Enter" }, fg(theme::FAINT))],
        Some(Item::OutDir),
    );
    p.row(
        vec![seg("Audio format ", fg(theme::MUTED)), seg(format!("‹ {} ›", batch_codec(s)), fg(theme::TEXT))],
        vec![seg("Space", fg(theme::FAINT))],
        Some(Item::Codec),
    );
    p.row(
        vec![seg("Muxer        ", fg(theme::MUTED)), seg(format!("‹ {} ›", s.muxer_name()), fg(theme::TEXT))],
        vec![seg("Space", fg(theme::FAINT))],
        Some(Item::Muxer),
    );
    let thr = match &app.edit {
        Some(e) if e.target == EditTarget::Threshold => editing(&e.buf),
        _ => seg(format!("{:.0} ms", s.settings.threshold_ms), fg(theme::TEXT)),
    };
    p.row(
        vec![seg("Verify       ", fg(theme::MUTED)), thr],
        vec![seg("- + · Enter types", fg(theme::FAINT))],
        Some(Item::Threshold),
    );
    p.row(
        vec![tick(s.settings.fill), seg("Fill stretches without dub", fg(theme::TEXT))],
        vec![seg("original audio", fg(theme::FAINT))],
        Some(Item::Fill),
    );
    p.row(
        vec![tick(s.settings.keep_failed), seg("Keep failed outputs", fg(theme::TEXT))],
        vec![seg("*.FAILED.mkv", fg(theme::FAINT))],
        Some(Item::KeepFailed),
    );

    p.blank();
    if s.phase == Phase::Batch {
        progress_card(p, app);
        return;
    }
    let (waiting, done) = f.counts();
    let text = match (waiting, done) {
        (0, 0) => "nothing to run".to_string(),
        (w, 0) => format!("{} waiting", plural(w, "pair", "pairs")),
        (w, d) => format!("{w} waiting · {d} done"),
    };
    p.line(vec![seg(text, fg(theme::MUTED))]);
    let w = p.w as usize;
    let label = format!("{:^w$}", format!("Run {}  F6", plural(waiting, "pair", "pairs")));
    let st = if s.can_run_batch() { theme::primary() } else { theme::chip() };
    p.buttons(vec![(label, st, Item::Act(Act::RunBatch))], vec![]);
    if f.targets.is_some() {
        p.buttons(vec![(" Pair again ".into(), theme::chip(), Item::Act(Act::PairAgain))], vec![]);
    }
    if f.rows.is_empty() {
        return;
    }
    p.blank();
    let paired = f.rows.iter().filter(|r| r.paired()).count();
    let mut title = format!("Pairs · {paired}");
    if f.rows.len() > paired {
        title.push_str(&format!(" · {} unpaired", f.rows.len() - paired));
    }
    p.section(&title);
    for (k, row) in f.rows.iter().enumerate() {
        let (word, st) = super::draw::status_word(row);
        let flag = match row.weakest() {
            _ if !row.paired() => seg("", fg(theme::FAINT)),
            Some(driftless_core::batch::Match::Similar) => seg("check", fg(theme::WARN_TEXT)),
            Some(driftless_core::batch::Match::Manual) => seg("chosen", fg(theme::FAINT)),
            _ => seg("", fg(theme::FAINT)),
        };
        p.row(
            vec![seg(format!("{word:^10}"), st), seg(format!(" {}", row.name()), fg(theme::TEXT))],
            vec![flag],
            Some(Item::Pair(k)),
        );
    }
}

/// The audio format the batch uses (`copy` runs as automatic).
pub fn batch_codec(s: &Session) -> &'static str {
    match s.codec_name() {
        "copy" => "auto",
        c => c,
    }
}

/// Missing tools from the installation check, one card each with where to get it: required ones
/// in red, optional ones in amber with "hide" (remembered).
fn notices(p: &mut P, app: &App) {
    for c in app.s.notices() {
        let (border, text, title) = if c.required {
            (theme::BAD, theme::BAD, "MISSING ")
        } else {
            (theme::WARN, theme::WARN_TEXT, "OPTIONAL ")
        };
        p.card_top(vec![seg(title, bold(border)), seg(c.name.clone(), bold(theme::TEXT))], vec![], border, None);
        p.card_text(&c.detail, fg(text), border);
        if let Some(u) = &c.url {
            p.card_text(&format!("Get it: {u}"), fg(theme::ACCENT), border);
        }
        if !c.required {
            let hide = vec![seg("Hide this notice", fg(theme::MUTED))];
            p.card_row(hide, vec![], Some(Item::HideNotice(c.name.clone())), border);
        }
        p.card_bottom(border);
        p.blank();
    }
}

fn sources(p: &mut P, app: &App) {
    let s = &app.s;
    let busy = s.busy();
    p.heading("Sources");
    p.para(
        "The best release first, then the donors. Tick what goes into the output; ◆ marks the track the \
         analysis measures (m pins another).",
        fg(theme::FAINT),
    );
    p.blank();

    let line = theme::LINE;
    // Target.
    match &s.target {
        None => {
            p.card_top(vec![seg("TARGET", bold(theme::TEXT_2))], vec![], theme::ACCENT, None);
            p.card_row(
                vec![seg("+ Add the target: the release whose picture you keep", bold(theme::ACCENT))],
                vec![],
                Some(Item::AddFile),
                theme::ACCENT,
            );
            p.card_text("Enter browses · or paste / drop a path onto the terminal", fg(theme::FAINT), theme::ACCENT);
            p.card_bottom(theme::ACCENT);
        }
        Some(t) => {
            let folder = t.path.parent().map(|d| d.display().to_string()).unwrap_or_default();
            p.card_top(
                vec![seg("TARGET ", bold(theme::TEXT_2)), seg(t.name(), bold(theme::TEXT))],
                vec![seg(folder, fg(theme::FAINT))],
                line,
                Some(Item::File(None)),
            );
            match &t.info {
                None => p.card_row(vec![seg("reading tracks…", fg(theme::MUTED))], vec![], None, line),
                Some(Err(e)) => p.card_text(e, fg(theme::BAD), line),
                Some(Ok(m)) => {
                    p.card_text(&format!("{} · picture kept as is", media_meta(m)), fg(theme::MUTED), line);
                    let effective = s.effective_target_ref();
                    for (k, a) in m.audio.iter().enumerate() {
                        let on = s.target_audio.get(k).copied().unwrap_or(false);
                        let (text, _) = audio_text(a, None);
                        let mark = analysis_mark(effective == Some(k), s.target_ref.is_none());
                        p.card_row(
                            vec![tick(on), seg(format!("a{k}  "), fg(theme::FAINT)), seg(text, track_style(on))],
                            vec![mark],
                            Some(Item::Track(None, Kind::Audio, k)),
                            line,
                        );
                    }
                    for (k, st) in m.subtitles.iter().enumerate() {
                        let on = s.target_subs.get(k).copied().unwrap_or(false);
                        p.card_row(
                            vec![
                                tick(on),
                                seg(format!("s{k}  "), fg(theme::FAINT)),
                                seg(sub_text(st), track_style(on)),
                            ],
                            vec![],
                            Some(Item::Track(None, Kind::Subtitle, k)),
                            line,
                        );
                    }
                }
            }
            p.card_bottom(line);
        }
    }

    // Donors.
    for (i, d) in s.donors.iter().enumerate() {
        p.blank();
        let c = theme::donor(i);
        let folder = d.src.path.parent().map(|x| x.display().to_string()).unwrap_or_default();
        p.card_top(
            vec![seg("● ", fg(c)), seg(format!("D{} ", i + 1), bold(c)), seg(d.src.name(), bold(theme::TEXT))],
            vec![seg(folder, fg(theme::FAINT))],
            line,
            Some(Item::File(Some(i))),
        );
        match &d.src.info {
            None => p.card_row(vec![seg("reading tracks…", fg(theme::MUTED))], vec![], None, line),
            Some(Err(e)) => p.card_text(e, fg(theme::BAD), line),
            Some(Ok(m)) => {
                let mut meta = media_meta(m);
                if d.analysis.is_some() {
                    meta.push_str(" · analyzed");
                }
                p.card_text(&meta, fg(theme::MUTED), line);
                let have: Vec<&str> = s
                    .target_info()
                    .map(|t| t.audio.iter().filter_map(|a| a.language.as_deref()).collect())
                    .unwrap_or_default();
                let guessed = lang::guess_from_filename(&d.src.path).map(|l| l.bib);
                let donor_ref = s.effective_donor_ref(i);
                for (k, a) in m.audio.iter().enumerate() {
                    let on = d.audio.get(k).copied().unwrap_or(false);
                    let (text, from_name) = audio_text(a, guessed);
                    let note = if from_name {
                        "from file name"
                    } else if a.language.as_deref().is_some_and(|l| have.contains(&l)) {
                        "target has it"
                    } else {
                        ""
                    };
                    let mut right = vec![];
                    if !note.is_empty() {
                        right.push(seg(format!("{note} "), fg(theme::FAINT)));
                    }
                    right.push(analysis_mark(donor_ref == Some(k), d.ref_track.is_none()));
                    p.card_row(
                        vec![tick(on), seg(format!("a{k}  "), fg(theme::FAINT)), seg(text, track_style(on))],
                        right,
                        Some(Item::Track(Some(i), Kind::Audio, k)),
                        line,
                    );
                }
                for (k, st) in m.subtitles.iter().enumerate() {
                    let on = d.subs.get(k).copied().unwrap_or(false);
                    p.card_row(
                        vec![tick(on), seg(format!("s{k}  "), fg(theme::FAINT)), seg(sub_text(st), track_style(on))],
                        vec![seg("retimed", fg(theme::FAINT))],
                        Some(Item::Track(Some(i), Kind::Subtitle, k)),
                        line,
                    );
                }
            }
        }
        p.card_bottom(line);
    }
    if s.target.is_some() && !busy {
        p.blank();
        p.row(
            vec![seg("+ Add a donor", bold(theme::ACCENT)), seg("  a · or paste / drop paths", fg(theme::FAINT))],
            vec![],
            Some(Item::AddFile),
        );
    }

    p.blank();
    if s.phase == Phase::Analyzing {
        progress_card(p, app);
        return;
    }
    let active = s.active_donors();
    let added: usize =
        active.iter().map(|&i| s.donors[i].audio.iter().chain(&s.donors[i].subs).filter(|x| **x).count()).sum();
    p.line(vec![seg(
        format!("{} · {} added", plural(active.len(), "donor", "donors"), plural(added, "track", "tracks")),
        fg(theme::MUTED),
    )]);
    if s.analyzed() {
        p.buttons(vec![], vec![(" Next: analysis  F3 › ".into(), theme::primary(), Item::Act(Act::Next))]);
    } else {
        let st = if s.can_analyze() { theme::primary() } else { theme::chip() };
        p.buttons(vec![], vec![(" Analyze  F5 ".into(), st, Item::Act(Act::Analyze))]);
    }
    if s.target.is_none() {
        p.para("Start with the target, then add one or more donors.", fg(theme::FAINT));
    } else if active.is_empty() && !s.donors.is_empty() {
        p.para("Tick at least one donor track.", fg(theme::FAINT));
    }
}

fn analysis_mark(on: bool, auto: bool) -> Seg {
    let (t, st) = match (on, auto) {
        (true, true) => ("◆ analysis", fg(theme::ACCENT)),
        (true, false) => ("◆ pinned", bold(theme::ACCENT)),
        _ => ("◇", fg(theme::FAINT)),
    };
    keyed(t, st, KeyCode::Char('m'))
}

fn track_style(on: bool) -> Style {
    fg(if on { theme::TEXT } else { theme::MUTED })
}

fn short_dir(d: &str, n: usize) -> String {
    let c: Vec<char> = d.chars().collect();
    if c.len() <= n { d.to_string() } else { format!("…{}", c[c.len() - n + 1..].iter().collect::<String>()) }
}

/// `[━━━●───]` for a value in 0..1.
fn gauge(v: f64, w: usize) -> String {
    let k = (v.clamp(0.0, 1.0) * (w - 1) as f64).round() as usize;
    (0..w)
        .map(|i| {
            if i == k {
                '●'
            } else if i < k {
                '━'
            } else {
                '─'
            }
        })
        .collect()
}

pub fn drift_word(d: DriftMode) -> &'static str {
    match d {
        DriftMode::Auto => "auto",
        DriftMode::Off => "off",
        DriftMode::On => "always",
    }
}

/// Sensitivity and drift rows for donor `i` (`None`: the defaults) inside a card.
fn seg_rows(p: &mut P, s: &Session, i: Option<usize>, line: Color) {
    let (so, note) = match i {
        Some(i) => match s.donors[i].seg {
            Some(o) => (o, "own · 0 default"),
            None => (s.settings.analysis.seg, "default · - +"),
        },
        None => (s.settings.analysis.seg, "- + · 0 resets"),
    };
    p.card_row(
        vec![
            seg("Sensitivity ", fg(theme::MUTED)),
            seg(gauge(so.sensitivity, 11), fg(theme::ACCENT)),
            seg(format!(" {:.2}", so.sensitivity), fg(theme::TEXT)),
        ],
        vec![seg(note, fg(theme::FAINT))],
        Some(Item::Sensitivity(i)),
        line,
    );
    p.card_row(
        vec![seg("Drift       ", fg(theme::MUTED)), seg(format!("‹ {} ›", drift_word(so.drift)), fg(theme::TEXT))],
        vec![seg("Space", fg(theme::FAINT))],
        Some(Item::Drift(i)),
        line,
    );
}

/// The analysis defaults and advanced numbers (folded).
fn analysis_settings(p: &mut P, app: &App) {
    let s = &app.s;
    let a = &s.settings.analysis;
    p.row(
        vec![seg(
            format!("Analysis: sensitivity {:.2} · drift {}", a.seg.sensitivity, drift_word(a.seg.drift)),
            fg(theme::MUTED),
        )],
        vec![seg(if app.analysis_open { "▾" } else { "▸" }, fg(theme::ACCENT))],
        Some(Item::AnalysisSettings),
    );
    if !app.analysis_open {
        return;
    }
    let line = theme::LINE;
    p.card_top(vec![seg("defaults for every donor", fg(theme::MUTED))], vec![], line, None);
    p.card_text("Sensitivity: 0 one offset … 1 every change", fg(theme::FAINT), line);
    seg_rows(p, s, None, line);
    let rows = [
        (Adv::MinProbes, "Per segment  ", format!("{}+ measurements", a.seg.min_probes), "- +"),
        (Adv::MinLength, "Shortest     ", format!("{:.0} s", a.seg.min_length), "- +"),
        (Adv::MinConfidence, "Confidence   ", format!("{:.2}", a.min_confidence), "re-analyze"),
        (Adv::ProbeStep, "Measure every", format!("{:.0} s", a.probe_step), "re-analyze"),
        (Adv::ProbeWindow, "Window       ", format!("{:.0} s", a.probe_window), "re-analyze"),
    ];
    for (k, label, value, note) in rows {
        p.card_row(
            vec![seg(label, fg(theme::MUTED)), seg(format!(" {value}"), fg(theme::TEXT))],
            vec![seg(note, fg(theme::FAINT))],
            Some(Item::Advanced(k)),
            line,
        );
    }
    p.card_bottom(line);
}

fn analysis(p: &mut P, app: &App) {
    let s = &app.s;
    let busy = s.busy();
    p.heading("Analysis");
    analysis_settings(p, app);
    let missing: Vec<usize> = s.active_donors().into_iter().filter(|&i| s.donors[i].analysis.is_none()).collect();
    if !missing.is_empty() {
        let names: Vec<String> = missing.iter().map(|i| format!("D{}", i + 1)).collect();
        p.row(
            vec![seg(format!("{} not analyzed yet. ", names.join(", ")), fg(theme::WARN_TEXT))],
            vec![seg(" Analyze  F5 ", theme::chip())],
            Some(Item::Act(Act::Analyze)),
        );
    }
    if s.phase == Phase::Analyzing {
        p.blank();
        progress_card(p, app);
    }
    let line = theme::LINE;
    for i in s.active_donors() {
        let d = &s.donors[i];
        let Some(a) = &d.analysis else { continue };
        let c = theme::donor(i);
        p.blank();
        p.card_top(
            vec![seg("● ", fg(c)), seg(format!("D{} ", i + 1), bold(c)), seg(d.src.name(), bold(theme::TEXT))],
            vec![],
            line,
            None,
        );
        let segs = a.segments.len();
        let drifting = a.segments.iter().filter(|s| s.drift != 0.0).count();
        let what = match (segs, drifting) {
            (1, 0) => format!("one offset, {:+.3} s", a.segments[0].offset),
            (1, _) => format!("one drifting offset, {:+.3} s", a.segments[0].offset),
            (n, 0) => format!("{n} segments"),
            (n, k) => format!("{n} segments, {k} drifting"),
        };
        p.card_text(&format!("Speed {}, {what}", a.speed.describe()), fg(theme::TEXT), line);
        let st = &a.stats;
        p.card_text(
            &format!(
                "median {:.1} ms · p95 {:.1} ms · {:.0} % in tolerance",
                st.median_abs_ms,
                st.p95_abs_ms,
                st.within_tolerance * 100.0
            ),
            fg(theme::MUTED),
            line,
        );
        if !a.gaps.is_empty() {
            let secs: f64 = a.gaps.iter().map(|g| g.end - g.start).sum();
            let n = a.gaps.len();
            p.card_text(
                &format!("{} without dub, {secs:.0} s in total", plural(n, "stretch", "stretches")),
                fg(theme::FAINT),
                line,
            );
        }
        for w in a.warnings.iter().filter(|w| w.starts_with("frame rates") || w.starts_with("speed is not")) {
            p.card_text(w, fg(theme::FAINT), line);
        }
        // Nudge row: the value (Enter types one, - + steps, 0 resets).
        let nudge = Item::Nudge(i, None);
        let value = match &app.edit {
            Some(e) if e.target == EditTarget::Nudge(i, None) => editing(&e.buf),
            _ => seg(format!(" {:+.0} ms ", d.nudge_ms), Style::new().fg(theme::TEXT).bg(theme::RAISED)),
        };
        let st = if busy { fg(theme::FAINT) } else { theme::chip() };
        p.card_row(
            vec![
                seg("Nudge  ", fg(theme::MUTED)),
                keyed("−", st, KeyCode::Char('-')),
                seg(" ", Style::new()),
                value,
                seg(" ", Style::new()),
                keyed("+", st, KeyCode::Char('+')),
            ],
            vec![seg("- + · Enter types", fg(theme::FAINT))],
            Some(nudge),
            line,
        );
        seg_rows(p, s, Some(i), line);
        if s.resegmenting() {
            p.card_text("updating the segments …", fg(theme::FAINT), line);
        }
        if segs > 1 {
            let open = app.expanded.contains(&i);
            let nudged = d.segment_nudges_ms.iter().filter(|x| **x != 0.0).count();
            let extra = if nudged > 0 { format!(" · {nudged} nudged") } else { String::new() };
            p.card_row(
                vec![seg(
                    format!("{} Nudge single segments ({segs}{extra})", if open { "▾" } else { "▸" }),
                    fg(theme::ACCENT),
                )],
                vec![],
                Some(Item::Segments(i)),
                line,
            );
            if open {
                for (k, sg) in a.segments.iter().enumerate() {
                    let v = d.segment_nudges_ms.get(k).copied().unwrap_or(0.0);
                    let value = match &app.edit {
                        Some(e) if e.target == EditTarget::Nudge(i, Some(k)) => editing(&e.buf),
                        _ => seg(format!("{v:+.0} ms"), if v != 0.0 { bold(theme::ACCENT) } else { fg(theme::MUTED) }),
                    };
                    p.card_row(
                        vec![
                            seg(format!("{:>2}  ", k + 1), fg(theme::FAINT)),
                            seg(format!("{} – {}  ", hms(sg.start), hms(sg.end)), fg(theme::TEXT_2)),
                            seg(
                                if sg.drift == 0.0 {
                                    format!("{:+.3} s", sg.offset)
                                } else {
                                    format!("{:+.3}→{:+.3} s", sg.offset, sg.at(sg.end))
                                },
                                fg(theme::MUTED),
                            ),
                        ],
                        vec![value],
                        Some(Item::Nudge(i, Some(k))),
                        line,
                    );
                }
            }
        }
        p.card_bottom(line);
    }
    if s.donors.iter().any(|d| d.analysis.as_ref().is_some_and(|a| !a.gaps.is_empty())) {
        p.blank();
        p.row(
            vec![tick(s.settings.fill), seg("Fill stretches without dub", fg(theme::TEXT))],
            vec![],
            Some(Item::Fill),
        );
        p.line(vec![seg("    with the original audio, level-matched per gap", fg(theme::FAINT))]);
    }
    if let Some(Err(e)) = &s.plan {
        p.para(e, fg(theme::BAD));
    }

    let checks = s.checks();
    let several = s.active_donors().len() > 1;
    p.blank();
    if checks.is_empty() {
        if s.analyzed() {
            p.para("Nothing to check: every stretch was measured clearly.", fg(theme::MUTED));
        }
    } else {
        p.line(vec![seg("TO CHECK", bold(theme::FAINT)), seg("   Enter moves the playhead there", fg(theme::FAINT))]);
        for (n, c) in checks.iter().enumerate() {
            let title = if several { format!("D{}: {}", c.donor + 1, c.title) } else { c.title.clone() };
            let (dc, tc) = if c.warn { (theme::WARN, theme::WARN_TEXT) } else { (theme::MUTED, theme::TEXT_2) };
            let w = p.w;
            p.boxed_row(0, w, vec![seg(" ◆ ", fg(dc)), seg(title, fg(tc))], vec![], Some(Item::Check(n)), None);
            p.boxed_row(0, w, vec![seg(format!("   {}", c.detail), fg(theme::FAINT))], vec![], None, None);
            // The detail line belongs to the same item (clicks, highlight).
            if let Some(r) = p.rows.last_mut() {
                r.sels.push(Sel { x0: 0, x1: w, item: Item::Check(n), key: None, nav: false });
            }
            if c.warn {
                p.tint_last(2, theme::WARN_BG);
            }
        }
    }
    p.blank();
    let next = if s.plan_ok().is_some() && !busy { theme::primary() } else { theme::chip() };
    p.buttons(
        vec![(" ‹ Back ".into(), theme::chip(), Item::Act(Act::Back))],
        vec![(" Next: output  F4 › ".into(), next, Item::Act(Act::Next))],
    );
}

fn output(p: &mut P, app: &App) {
    let s = &app.s;
    p.heading("Output and verify");
    let Some(plan) = s.plan_ok() else {
        p.para("Analyze first.", fg(theme::MUTED));
        return;
    };
    p.blank();
    p.section("File");
    let name = match &app.edit {
        Some(e) if e.target == EditTarget::Output => editing(&e.buf),
        _ => {
            let n = plan.output.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            seg(n, fg(theme::TEXT))
        }
    };
    p.row(vec![name], vec![keyed(" Folder… ", theme::chip(), KeyCode::Char('f'))], Some(Item::OutFile));
    // The folder chip opens the folder picker.
    if let Some(r) = p.rows.last_mut() {
        for sel in r.sels.iter_mut().filter(|x| x.key == Some(KeyCode::Char('f'))) {
            sel.item = Item::Act(Act::ChooseFolder);
            sel.key = None;
            sel.nav = true;
        }
    }
    let dir = plan.output.parent().map(|d| d.display().to_string()).unwrap_or_default();
    let next_to = s.target_info().and_then(|t| t.path.parent()).is_some_and(|d| Some(d) == plan.output.parent());
    p.line(vec![seg(
        if next_to { format!("{} · next to the target", short_dir(&dir, 30)) } else { short_dir(&dir, 44) },
        fg(theme::FAINT),
    )]);
    if plan.output.exists() && s.result.is_none() {
        p.para("This file exists and will be replaced after a confirmation.", fg(theme::WARN_TEXT));
    }

    p.blank();
    p.line(vec![
        seg("TRACKS IN THE OUTPUT", bold(theme::FAINT)),
        seg("  Space default · l lang · t title · Shift ↑↓ reorder", fg(theme::FAINT)),
    ]);
    let t = s.target_info();
    let target_default = t.and_then(|t| t.audio.iter().find(|a| a.default).map(|a| a.order));
    let effective = match s.default_audio {
        DefaultPick::Keep => target_default.map(DefaultPick::Target).unwrap_or(DefaultPick::Keep),
        x => x,
    };
    let names_of = |donor: Option<usize>| match donor {
        None => &s.target_names,
        Some(i) => &s.donors[i].names,
    };
    let track = |p: &mut P, donor: Option<usize>, kind: Kind, k: usize, lang: Option<String>, what: String| {
        let chosen = names_of(donor).iter().find(|n| n.0 == kind && n.1 == k);
        let lang = chosen.and_then(|n| n.2.language.clone()).or(lang);
        let tag = match donor {
            None => seg("T   ", fg(theme::MUTED)),
            Some(i) => seg(format!("D{:<2} ", i + 1), bold(theme::donor(i))),
        };
        let dflt = match (kind, donor) {
            (Kind::Audio, None) => effective == DefaultPick::Target(k),
            (Kind::Audio, Some(i)) => effective == DefaultPick::Donor(i, k),
            _ => false,
        };
        let dot = match kind {
            Kind::Audio => keyed(
                if dflt { "● " } else { "○ " },
                fg(if dflt { theme::ACCENT } else { theme::FAINT }),
                KeyCode::Char(' '),
            ),
            Kind::Subtitle => seg("  ", Style::new()),
        };
        let code = lang.as_deref().and_then(lang::normalize).map(|l| l.bib).unwrap_or("und");
        let title = chosen.and_then(|n| n.2.title.clone()).or_else(|| planned_title(s, donor, kind, k));
        let title = match &app.edit {
            Some(e) if e.target == EditTarget::Title(donor, kind, k) => editing(&e.buf),
            _ => match title.filter(|x| !x.is_empty()) {
                Some(x) => keyed(x, fg(theme::TEXT), KeyCode::Char('t')),
                None => keyed("no title", fg(theme::FAINT).add_modifier(Modifier::ITALIC), KeyCode::Char('t')),
            },
        };
        let mut right = vec![seg(what, fg(theme::FAINT))];
        if donor.is_some() {
            right.push(seg(" +", bold(theme::GOOD)));
        }
        p.row(
            vec![tag, dot, keyed(format!("{code} "), fg(theme::TEXT_2), KeyCode::Char('l')), title],
            right,
            Some(Item::OutTrack(donor, kind, k)),
        );
    };
    // In output order.
    for id in plan.order(Kind::Audio).into_iter().chain(plan.order(Kind::Subtitle)) {
        let (kind, k) = (id.kind, id.order);
        match (id.source, kind) {
            (Source::Target, Kind::Audio) => {
                let Some(a) = t.and_then(|t| t.audio.get(k)) else { continue };
                let what = format!("{} {}", codec_label(&a.codec), channels(a.channels));
                track(p, None, kind, k, a.language.clone(), what);
            }
            (Source::Target, Kind::Subtitle) => {
                let Some(st) = t.and_then(|t| t.subtitles.get(k)) else { continue };
                track(p, None, kind, k, st.language.clone(), format!("{} subs", codec_label(&st.codec)));
            }
            (Source::Donor(d), Kind::Audio) => {
                let Some(a) = plan.donors[d].audio.iter().find(|a| a.track == k) else { continue };
                let est = driftless_core::report::approx_size(a.est_bitrate, s.duration()).unwrap_or_default();
                let what = format!("{} {est}", codec_word(a.codec)).trim_end().into();
                track(p, Some(s.plan_donors[d]), kind, k, a.language.clone(), what);
            }
            (Source::Donor(d), Kind::Subtitle) => {
                let Some(x) = plan.donors[d].subs.iter().find(|x| x.track == k) else { continue };
                track(p, Some(s.plan_donors[d]), kind, k, x.language.clone(), "subs, retimed".into());
            }
        }
    }

    p.blank();
    if let Some(c) = s.codec_choices.get(s.settings.codec) {
        let smaller = s
            .codec_choices
            .iter()
            .filter(|o| o.possible)
            .filter_map(|o| o.bytes)
            .min()
            .is_some_and(|m| c.bytes.is_some_and(|b| m * 2 < b));
        p.row(
            vec![
                seg("Audio format ", fg(theme::MUTED)),
                seg(format!("‹ {} ›", c.label), fg(theme::TEXT)),
                seg(format!(" {}", c.size()), fg(theme::FAINT)),
            ],
            vec![seg(if smaller { "Space: smaller" } else { "Space" }, fg(theme::FAINT))],
            Some(Item::Codec),
        );
    }
    let muxer = if plan.muxer == Muxer::Mkvmerge { "mkvmerge" } else { "ffmpeg" };
    let mut opts = format!("Muxer {muxer} · verify within {:.0} ms", s.settings.threshold_ms);
    if plan.tweaks.drop_chapters {
        opts.push_str(" · no chapters");
    }
    if plan.tweaks.drop_attachments {
        opts.push_str(" · no attachments");
    }
    p.row(
        vec![seg(opts, fg(theme::MUTED))],
        vec![seg(if app.more_options { "▾ options  o" } else { "▸ options  o" }, fg(theme::ACCENT))],
        Some(Item::More),
    );
    if app.more_options {
        let line = theme::LINE;
        p.card_top(vec![seg("more options", fg(theme::MUTED))], vec![], line, None);
        p.card_row(
            vec![seg("Muxer      ", fg(theme::MUTED)), seg(format!("‹ {} ›", s.muxer_name()), fg(theme::TEXT))],
            vec![seg(short_dir(&plan.muxer_reason, 24), fg(theme::FAINT))],
            Some(Item::Muxer),
            line,
        );
        let thr = match &app.edit {
            Some(e) if e.target == EditTarget::Threshold => editing(&e.buf),
            _ => seg(format!("{:.0} ms", s.settings.threshold_ms), fg(theme::TEXT)),
        };
        p.card_row(
            vec![seg("Verify     ", fg(theme::MUTED)), thr],
            vec![seg("- + · Enter types", fg(theme::FAINT))],
            Some(Item::Threshold),
            line,
        );
        p.card_row(
            vec![tick(s.settings.strict_interleave), seg("Strict interleaving", fg(theme::TEXT))],
            vec![seg("-max_interleave_delta 0", fg(theme::FAINT))],
            Some(Item::Strict),
            line,
        );
        p.card_row(
            vec![tick(s.settings.keep_failed), seg("Keep a failed output", fg(theme::TEXT))],
            vec![seg("*.FAILED.mkv", fg(theme::FAINT))],
            Some(Item::KeepFailed),
            line,
        );
        p.card_row(
            vec![tick(s.drop_chapters), seg("Remove chapters", fg(theme::TEXT))],
            vec![],
            Some(Item::DropChapters),
            line,
        );
        p.card_row(
            vec![tick(s.drop_attachments), seg("Remove attachments", fg(theme::TEXT))],
            vec![seg("fonts, covers", fg(theme::FAINT))],
            Some(Item::DropAttachments),
            line,
        );
        p.card_bottom(line);
    }

    p.blank();
    match (&s.result, s.phase) {
        (_, Phase::Muxing) => progress_card(p, app),
        (Some(r), _) => {
            result_card(p, app, r);
            before_after(p, app);
        }
        (None, _) => {
            p.para("The video is copied, not re-encoded. The file is kept only if it verifies.", fg(theme::FAINT));
            let w = p.w as usize;
            let label = format!("{:^w$}", "Mux + verify  F6");
            let st = if s.can_mux() { theme::primary() } else { theme::chip() };
            p.buttons(vec![(label, st, Item::Act(Act::Mux))], vec![]);
        }
    }
    p.blank();
    let mut right = vec![];
    if s.result.as_ref().is_some_and(|r| r.file.is_some()) {
        right.push((" Open folder ".into(), theme::chip(), Item::Act(Act::OpenFolder)));
    }
    if s.result.is_some() {
        right.push((" Next film › ".into(), theme::primary(), Item::Act(Act::NextFilm)));
    }
    p.buttons(vec![(" ‹ Back ".into(), theme::chip(), Item::Act(Act::Back))], right);
}

fn result_card(p: &mut P, app: &App, r: &driftless_core::pipeline::MuxResult) {
    let (line, badge, bg, word) = match r.verdict {
        Verdict::Pass => (theme::GOOD, theme::GOOD, theme::GOOD_BG, " PASS "),
        Verdict::Unverified => (theme::WARN, theme::WARN, theme::WARN_BG, " UNVERIFIED "),
        Verdict::Fail => (theme::BAD, theme::BAD, theme::BAD_BG, " FAIL "),
    };
    let start = p.rows.len();
    p.card_top(
        vec![seg(word, Style::new().fg(theme::ON_ACCENT).bg(badge).add_modifier(Modifier::BOLD))],
        vec![],
        line,
        None,
    );
    let what = match (&r.file, r.verdict) {
        (Some(f), Verdict::Pass) => {
            format!("{} written", f.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default())
        }
        (Some(f), Verdict::Unverified) => format!(
            "{} written; the sync could not be measured, check it by ear",
            f.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
        ),
        (Some(f), Verdict::Fail) => format!("kept as {}", f.display()),
        (None, _) => "nothing written".to_string(),
    };
    p.card_text(&what, fg(theme::TEXT), line);
    for t in &r.verification.tracks {
        let c = match (t.pass, t.measured) {
            (true, _) => theme::TEXT_2,
            (false, false) => theme::WARN_TEXT,
            (false, true) => theme::BAD,
        };
        p.card_text(&format!("{}: {}", t.label, t.detail), fg(c), line);
    }
    let failed: Vec<&str> = r.verification.checks.iter().filter(|c| !c.pass).map(|c| c.name.as_str()).collect();
    if failed.is_empty() {
        p.card_text("✓ Tracks, tags, duration and interleaving checked.", fg(theme::GOOD), line);
    } else {
        p.card_text(&format!("Failed: {}", failed.join(", ")), fg(theme::BAD), line);
    }
    for f in &r.mux.fixes {
        p.card_text(&format!("Fixed: {f}"), fg(theme::WARN_TEXT), line);
    }
    if !r.mux.warnings.is_empty() {
        p.card_text(&format!("{} muxer warning(s) · F8 log", r.mux.warnings.len()), fg(theme::WARN_TEXT), line);
    }
    p.card_row(
        vec![seg(
            format!("{} every check ({})", if app.show_checks { "▾" } else { "▸" }, r.verification.checks.len()),
            fg(theme::ACCENT),
        )],
        vec![seg("c", fg(theme::FAINT))],
        Some(Item::AllChecks),
        line,
    );
    if app.show_checks {
        for c in &r.verification.checks {
            let (m, col) = if c.pass { ("✓", theme::GOOD) } else { ("✗", theme::BAD) };
            let w = p.w as usize - 4;
            for (k, l) in wrap(&format!("{}: {}", c.name, c.detail), w - 2).into_iter().enumerate() {
                let mark = if k == 0 { seg(format!("{m} "), fg(col)) } else { seg("  ", Style::new()) };
                p.card_row(vec![mark, seg(l, fg(theme::TEXT_2))], vec![], None, line);
            }
        }
    }
    p.card_bottom(line);
    let n = p.rows.len() - start - 2;
    let len = p.rows.len();
    for r in &mut p.rows[len - 1 - n..len - 1] {
        if r.bg.is_none() {
            r.bg = Some((1, p.w - 1, bg));
        }
    }
}

fn before_after(p: &mut P, app: &App) {
    let s = &app.s;
    let (Some(t), Some(r), Some(plan)) = (s.target_info(), &s.result, s.plan_ok()) else { return };
    let Some(file) = &r.file else { return };
    let size = |x: &std::path::Path| std::fs::metadata(x).map(|m| m.len() as f64 / 1e9).unwrap_or(0.0);
    p.blank();
    p.section("Before and after");
    p.line(vec![
        seg("Before ", bold(theme::TEXT_2)),
        seg(format!("{} · {:.2} GB", t.name(), size(&t.path)), fg(theme::MUTED)),
    ]);
    for a in &t.audio {
        let kept = plan.target_audio.contains(&a.order);
        let mut v =
            vec![seg(format!("  {}", audio_text(a, None).0), fg(if kept { theme::TEXT_2 } else { theme::FAINT }))];
        if !kept {
            v.push(seg("  − removed", fg(theme::BAD)));
        }
        p.line(v);
    }
    for x in &t.subtitles {
        let kept = plan.target_subs.contains(&x.order);
        let mut v = vec![seg(format!("  {}", sub_text(x)), fg(if kept { theme::TEXT_2 } else { theme::FAINT }))];
        if !kept {
            v.push(seg("  − removed", fg(theme::BAD)));
        }
        p.line(v);
    }
    let name = file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    p.line(vec![seg("After  ", bold(theme::TEXT_2)), seg(format!("{name} · {:.2} GB", size(file)), fg(theme::MUTED))]);
    match &s.output_info {
        None => p.line(vec![seg("  reading the new file…", fg(theme::MUTED))]),
        Some(Err(e)) => p.para(e, fg(theme::BAD)),
        Some(Ok(o)) => {
            for a in &o.audio {
                let title = a.title.as_deref().map(|x| format!(" \"{x}\"")).unwrap_or_default();
                let mut v = vec![seg(format!("  {}{title}", audio_text(a, None).0), fg(theme::TEXT))];
                if plan.is_added(Kind::Audio, a.order) {
                    v.push(seg("  + new", fg(theme::GOOD)));
                }
                if a.default {
                    v.push(seg("  default", fg(theme::MUTED)));
                }
                p.line(v);
            }
            for x in &o.subtitles {
                let mut v = vec![seg(format!("  {}", sub_text(x)), fg(theme::TEXT))];
                if plan.is_added(Kind::Subtitle, x.order) {
                    v.push(seg("  + new", fg(theme::GOOD)));
                }
                p.line(v);
            }
        }
    }
}
