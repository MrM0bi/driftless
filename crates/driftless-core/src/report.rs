//! Human-readable summaries of analysis, plan and verification, as lines (printed by the CLI,
//! shown in the TUI and GUI).

use crate::analyze::{Analysis, ResidualStats};
use crate::probe::MediaInfo;
use crate::verify::Verification;
use crate::{Codec, Plan, Rational};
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

/// `950 MB`, `1.9 GB`.
pub fn size(bytes: u64) -> String {
    let gb = bytes as f64 / 1e9;
    if gb >= 1.0 { format!("{gb:.1} GB") } else { format!("{:.0} MB", bytes as f64 / 1e6) }
}

/// `≈ 950 MB` for a track of `bitrate` over `duration` seconds.
pub fn approx_size(bitrate: Option<u64>, duration: f64) -> Option<String> {
    bitrate.filter(|_| duration > 0.0).map(|b| format!("≈ {}", size((b as f64 * duration / 8.0) as u64)))
}

fn codec_line(a: &crate::plan::NewAudio) -> String {
    match a.codec {
        Codec::Copy => "copy".to_string(),
        Codec::Flac => format!("flac {} Hz {} bit", a.sample_rate, a.bits),
        c => format!(
            "{} {} Hz{}",
            c.encoder().unwrap_or("?"),
            a.sample_rate,
            a.bitrate.as_ref().filter(|_| c != Codec::Flac).map(|b| format!(" {b}")).unwrap_or_default()
        ),
    }
}

/// The plan: kept target tracks, then per donor its timeline and added tracks.
/// `donors[i]` is the probe of `p.donors[i]`.
pub fn plan_lines(p: &Plan, target: &MediaInfo, donors: &[MediaInfo]) -> Vec<String> {
    let mut l = vec!["plan:".to_string()];
    let keep = |n: usize, all: usize| if n == all { "all".to_string() } else { format!("{n} of {all}") };
    l.push(format!(
        "  keep    target video, audio {}, subtitles {}",
        keep(p.target_audio.len(), target.audio.len()),
        keep(p.target_subs.len(), target.subtitles.len())
    ));
    for &t in &p.target_audio {
        let d = p.default_audio
            == Some(crate::plan::TrackId::new(crate::plan::Source::Target, crate::plan::Kind::Audio, t));
        l.push(format!("          audio {}{}", target.audio[t].describe(), if d { "  [default]" } else { "" }));
    }
    for (i, (dp, d)) in p.donors.iter().zip(donors).enumerate() {
        l.push(format!("  donor {} {}", i + 1, d.name()));
        l.push(format!("    speed   {}", dp.speed.describe()));
        if dp.segments.len() == 1 {
            l.push(format!("    delay   {:+.3} s", dp.segments[0].offset));
        } else {
            for (k, s) in dp.segments.iter().enumerate() {
                let extra = dp.segment_nudges.get(k).copied().unwrap_or(0.0);
                let note =
                    if extra != 0.0 { format!("  (segment nudge {:+.0} ms)", extra * 1000.0) } else { String::new() };
                l.push(format!("    from {}  delay {:+.3} s{note}", hms(s.start), s.offset));
            }
        }
        if dp.nudge != 0.0 {
            l.push(format!("    nudge   {:+.0} ms (included above)", dp.nudge * 1000.0));
        }
        if !dp.gaps.is_empty() && !dp.audio.is_empty() {
            let what =
                if dp.fill { format!("original audio ({:+.1} dB)", dp.fill_gain_db) } else { "silence".to_string() };
            l.push(format!("    gaps    {} filled with {what}:", dp.gaps.len()));
            for g in &dp.gaps {
                l.push(format!(
                    "            {} - {}  {:?} ({:.1} s)",
                    hms(g.start),
                    hms(g.end),
                    g.kind,
                    g.end - g.start
                ));
            }
        }
        for a in &dp.audio {
            l.push(format!(
                "    add     audio {} as {} {}{}",
                d.audio[a.track].describe(),
                a.language.as_deref().unwrap_or("und (set --lang)"),
                a.title.as_deref().map(|t| format!("\"{t}\"")).unwrap_or_default(),
                if a.default { "  [default]" } else { "" }
            ));
            let est = approx_size(a.est_bitrate, target.duration).map(|s| format!(", {s}")).unwrap_or_default();
            l.push(format!("            codec {}{est} ({})", codec_line(a), a.codec_reason));
        }
        for s in &dp.subs {
            l.push(format!(
                "    add     subtitles {} as {}",
                d.subtitles[s.track].describe(),
                s.language.as_deref().unwrap_or("und")
            ));
        }
    }
    for r in &p.target_renames {
        let what = if r.kind == crate::plan::Kind::Audio { "audio" } else { "subtitles" };
        let mut parts = Vec::new();
        if let Some(lang) = &r.language {
            parts.push(format!("language {lang}"));
        }
        if let Some(t) = &r.title {
            parts.push(format!("title \"{t}\""));
        }
        l.push(format!("  rename  target {what} #{}: {}", r.order, parts.join(", ")));
    }
    if p.reordered() {
        for kind in [crate::plan::Kind::Audio, crate::plan::Kind::Subtitle] {
            let o: Vec<String> = p.order(kind).iter().map(|t| t.label()).collect();
            if !o.is_empty() {
                let what = if kind == crate::plan::Kind::Audio { "audio" } else { "subs " };
                l.push(format!("  order   {what} {}", o.join(", ")));
            }
        }
    }
    let mut tw = Vec::new();
    if p.tweaks.strict_interleave {
        tw.push("strict interleaving (-max_interleave_delta 0)");
    }
    if p.tweaks.drop_chapters {
        tw.push("no chapters");
    }
    if p.tweaks.drop_attachments {
        tw.push("no attachments");
    }
    if !tw.is_empty() {
        l.push(format!("  options {}", tw.join(", ")));
    }
    let muxer = if p.muxer == crate::plan::Muxer::Mkvmerge { "mkvmerge" } else { "ffmpeg" };
    l.push(format!("  muxer   {muxer} ({})", p.muxer_reason));
    l.push(format!("  output  {}", p.output.display()));
    l
}

pub fn verification_lines(v: &Verification) -> Vec<String> {
    let mut l = vec!["verification:".to_string()];
    for c in &v.checks {
        l.push(format!("  [{}] {:<14} {}", if c.pass { " ok " } else { "FAIL" }, c.name, c.detail));
    }
    for t in &v.tracks {
        let mark = if t.pass {
            " ok "
        } else if t.measured {
            "FAIL"
        } else {
            " ?? "
        };
        l.push(format!("  [{mark}] sync {:<9} {}", t.label, t.detail));
        if !t.worst.is_empty() {
            l.push("         worst probes:".into());
            for p in t.worst.iter().take(5) {
                l.push(format!("           at {}  {:+.1} ms  (r {:.2})", hms(p.target_time), p.residual * 1000.0, p.r));
            }
        }
    }
    l
}
