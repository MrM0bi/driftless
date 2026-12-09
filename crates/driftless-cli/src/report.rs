//! Human-readable summaries of analysis, plan and verification, as lines (printed by the CLI,
//! shown in the TUI log).

use driftless_core::analyze::{Analysis, ResidualStats};
use driftless_core::probe::MediaInfo;
use driftless_core::verify::Verification;
use driftless_core::{Codec, Plan, Rational};
use std::path::Path;

pub fn hms(t: f64) -> String {
    let s = t.abs().round() as i64;
    format!("{}{}:{:02}:{:02}", if t < 0.0 { "-" } else { "" }, s / 3600, s / 60 % 60, s % 60)
}

pub fn name(p: &Path) -> String {
    p.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
}

pub fn fps(f: Option<Rational>) -> String {
    f.map(|f| format!("{:.3} fps", f.to_f64())).unwrap_or_else(|| "no video".into())
}

/// One-line summary of a probed file.
pub fn media_line(m: &MediaInfo) -> String {
    let video = m.video.as_ref().map(|v| format!("{} {}x{} {}", v.codec, v.width, v.height, fps(v.fps)));
    let subs = if m.subtitles.is_empty() { String::new() } else { format!("  {} subs", m.subtitles.len()) };
    format!(
        "{}  {}{subs}  audio: {}",
        hms(m.duration),
        video.unwrap_or_else(|| "audio only".into()),
        m.audio.iter().map(|a| a.describe()).collect::<Vec<_>>().join(", ")
    )
}

pub fn stats_line(label: &str, s: &ResidualStats) -> String {
    format!(
        "  {label:<10} median {:>5.1} ms  p95 {:>5.1} ms  {:>3.0}% in tolerance",
        s.median_abs_ms,
        s.p95_abs_ms,
        s.within_tolerance * 100.0
    )
}

pub fn analysis_lines(a: &Analysis) -> Vec<String> {
    let mut l = Vec::new();
    l.push(format!("target  {}  {}  {}", name(&a.target.path), fps(a.target_fps), a.target.description));
    l.push(format!("donor   {}  {}  {}", name(&a.donor.path), fps(a.donor_fps), a.donor.description));
    l.push(String::new());
    l.push("speed candidates (coarse search):".into());
    for c in &a.candidates {
        l.push(format!(
            "  {:>11}  {:<28} {:>2}/{:<2} windows agree  offset {:>+9.3} s{}",
            c.speed.to_string(),
            c.label,
            c.agreeing,
            c.windows,
            c.offset,
            if c.from_fps { "  [fps]" } else { "" }
        ));
    }
    l.push(String::new());
    l.push("offset curve (target - donor, every ~5 min):".into());
    let mut probes: Vec<_> = a.probes.iter().filter(|p| p.confident).collect();
    probes.sort_by(|x, y| x.donor_time.total_cmp(&y.donor_time));
    let mut next = f64::MIN;
    for p in probes {
        if p.target_time < next {
            continue;
        }
        next = p.target_time + 300.0;
        l.push(format!(
            "  donor {}  ->  target {}   offset {:>+8.3} s   residual {:>+6.1} ms   r {:.2}",
            hms(p.donor_time),
            hms(p.target_time),
            p.offset,
            p.segment_residual * 1000.0,
            p.r
        ));
    }
    l.push(String::new());
    l.push(format!(
        "fit: speed {}  offset {:+.3} s  ({} probes, {} confident)",
        a.speed.describe(),
        a.offset,
        a.stats.probes,
        a.stats.confident
    ));
    l.push(stats_line("linear", &a.linear_stats));
    if a.segments.len() > 1 {
        l.push(stats_line("segmented", &a.stats));
        l.push(String::new());
        l.push("segments (offset steps; cuts placed in quiet spots):".into());
        for g in &a.segments {
            l.push(format!(
                "  {:>9.3} - {:>9.3} s  ({} - {})  offset {:+.3} s  ({} probes)",
                g.start,
                g.end,
                hms(g.start),
                hms(g.end),
                g.offset,
                g.probes
            ));
        }
    }
    for w in &a.warnings {
        l.push(format!("warning: {w}"));
    }
    l
}

pub fn plan_lines(p: &Plan, d: &MediaInfo) -> Vec<String> {
    let mut l = vec!["plan:".to_string()];
    l.push(format!("  add     donor {}", d.audio[p.donor_track].describe()));
    l.push(format!(
        "  as      {} {}{}",
        p.language.as_deref().unwrap_or("und (set --lang)"),
        p.title.as_deref().map(|t| format!("\"{t}\"")).unwrap_or_default(),
        if p.default { "  [default]" } else { "" }
    ));
    l.push(format!("  speed   {}", p.speed.describe()));
    if p.segments.len() == 1 {
        l.push(format!("  delay   {:+.3} s", p.segments[0].offset));
    } else {
        for s in &p.segments {
            l.push(format!("  from {}  delay {:+.3} s", hms(s.start), s.offset));
        }
    }
    if p.nudge != 0.0 {
        l.push(format!("  nudge   {:+.0} ms (included above)", p.nudge * 1000.0));
    }
    let codec = match p.codec {
        Codec::Copy => "copy".to_string(),
        c => format!(
            "{} {} Hz{}",
            c.encoder().unwrap_or("?"),
            p.sample_rate,
            p.bitrate.as_ref().filter(|_| c != Codec::Flac).map(|b| format!(" {b}")).unwrap_or_default()
        ),
    };
    if !p.gaps.is_empty() {
        let what = if p.fill { format!("original audio ({:+.1} dB)", p.fill_gain_db) } else { "silence".to_string() };
        l.push(format!("  gaps    {} filled with {what}:", p.gaps.len()));
        for g in &p.gaps {
            l.push(format!("          {} - {}  {:?} ({:.1} s)", hms(g.start), hms(g.end), g.kind, g.end - g.start));
        }
    }
    l.push(format!("  codec   {codec} ({})", p.codec_reason));
    l.push(format!("  output  {}", p.output.display()));
    l
}

pub fn verification_lines(v: &Verification) -> Vec<String> {
    let mut l = vec!["verification:".to_string()];
    for c in &v.checks {
        l.push(format!("  [{}] {:<14} {}", if c.pass { " ok " } else { "FAIL" }, c.name, c.detail));
    }
    if !v.worst.is_empty() {
        l.push("  worst probes:".into());
        for p in &v.worst {
            l.push(format!("    at {}  {:+.1} ms  (r {:.2})", hms(p.target_time), p.residual * 1000.0, p.r));
        }
    }
    l
}
