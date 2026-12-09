//! Verify a muxed output: re-measure the new track against the target's reference track along the
//! whole runtime, and check the container layout.

use crate::analyze::{AnalyzeOptions, Probe, ResidualStats, fine_probes, residual_stats};
use crate::decode;
use crate::features::detrend;
use crate::probe::{MediaInfo, probe};
use crate::{Progress, Tools, lang};
use anyhow::Result;
use serde::Serialize;
use std::path::Path;

#[derive(Clone, Debug, Serialize)]
pub struct Check {
    pub name: String,
    pub pass: bool,
    pub detail: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct Verification {
    pub pass: bool,
    pub threshold_ms: f64,
    pub checks: Vec<Check>,
    pub stats: ResidualStats,
    /// Confident probes off by more than the threshold, worst first (at most 10).
    pub worst: Vec<Probe>,
    pub probes: Vec<Probe>,
}

/// Minimum share of confident probes within the threshold.
pub const MIN_WITHIN: f64 = 0.90;

#[allow(clippy::too_many_arguments)]
pub fn verify(
    tools: &Tools,
    output: &Path,
    target: &MediaInfo,
    ref_track: usize,
    new_track: usize,
    language: Option<&str>,
    expected_offset: f64,
    threshold_ms: f64,
    cache: Option<&Path>,
    progress: &dyn Progress,
) -> Result<Verification> {
    progress.stage("verifying: container");
    let out = probe(tools, output)?;
    if new_track >= out.audio.len() {
        anyhow::bail!("{} has no audio track {new_track}", output.display());
    }
    let mut checks = Vec::new();
    checks.push(Check {
        name: "audio tracks".into(),
        pass: out.audio.len() == target.audio.len() + 1,
        detail: format!("{} in output, {} in target", out.audio.len(), target.audio.len()),
    });
    let same_video = match (&out.video, &target.video) {
        (Some(o), Some(t)) => o.codec == t.codec && o.width == t.width && o.height == t.height && o.fps == t.fps,
        (None, None) => true,
        _ => false,
    };
    checks.push(Check {
        name: "video copied".into(),
        pass: same_video,
        detail: out
            .video
            .as_ref()
            .map(|v| {
                format!(
                    "{} {}x{} @ {} fps",
                    v.codec,
                    v.width,
                    v.height,
                    v.fps.map(|f| f.to_string()).unwrap_or("?".into())
                )
            })
            .unwrap_or_default(),
    });
    let got_lang = out.audio.get(new_track).and_then(|a| a.language.clone());
    let want_lang = language.and_then(lang::normalize).map(|l| l.bib.to_string());
    checks.push(Check {
        name: "language tag".into(),
        pass: got_lang == want_lang,
        detail: format!("{} (wanted {})", got_lang.as_deref().unwrap_or("und"), want_lang.as_deref().unwrap_or("und")),
    });
    let dur_ok = (out.duration - target.duration).abs() < 2.0;
    checks.push(Check {
        name: "duration".into(),
        pass: dur_ok,
        detail: format!("{:.2} s output vs {:.2} s target", out.duration, target.duration),
    });

    progress.stage("verifying: target reference audio");
    let env_ref = decode::envelope(tools, &target.path, ref_track, target.duration, cache, progress)?;
    progress.stage("verifying: new track");
    let env_new = decode::envelope(tools, output, new_track, out.duration, None, progress)?;
    progress.stage("verifying: sync");
    let opts = AnalyzeOptions {
        search_margin: 1.0,
        wide_margin: 0.0,
        tolerance: threshold_ms / 1000.0,
        ..AnalyzeOptions::default()
    };
    let ft = detrend(&env_ref.data, 250);
    let fn_ = detrend(&env_new.data, 250);
    let mut probes = fine_probes(&ft, &fn_, 1.0, -expected_offset, &opts, progress);
    for p in probes.iter_mut() {
        p.segment_residual = p.residual;
        p.inlier = p.confident && p.residual.abs() <= opts.tolerance;
    }
    let stats = residual_stats(&probes, opts.tolerance, |p| p.residual);
    let enough = stats.confident >= 20.max(probes.len() / 4);
    checks.push(Check {
        name: "measurable".into(),
        pass: enough,
        detail: format!("{} of {} probes confident", stats.confident, stats.probes),
    });
    checks.push(Check {
        name: "sync".into(),
        pass: enough && stats.within_tolerance >= MIN_WITHIN && stats.median_abs_ms <= threshold_ms / 2.0,
        detail: format!(
            "{:.0}% within {threshold_ms:.0} ms, median {:.1} ms, p95 {:.1} ms, max {:.1} ms",
            stats.within_tolerance * 100.0,
            stats.median_abs_ms,
            stats.p95_abs_ms,
            stats.max_abs_ms
        ),
    });
    let mut worst: Vec<Probe> =
        probes.iter().filter(|p| p.confident && p.residual.abs() * 1000.0 > threshold_ms).cloned().collect();
    worst.sort_by(|a, b| b.residual.abs().total_cmp(&a.residual.abs()));
    worst.truncate(10);
    Ok(Verification { pass: checks.iter().all(|c| c.pass), threshold_ms, checks, stats, worst, probes })
}

/// Packet hashes per stream (`ffmpeg -f streamhash`), with the given stream selection.
fn stream_hashes(tools: &Tools, path: &Path, map: &[String]) -> Result<Vec<String>> {
    let mut cmd = tools.ffmpeg();
    cmd.arg("-i").arg(path).args(map).args(["-f", "streamhash", "-hash", "md5", "pipe:1"]);
    let out = crate::tools::run_capture(&mut cmd)?;
    Ok(String::from_utf8_lossy(&out).lines().map(|l| l.split_once(',').map_or(l, |x| x.1).to_string()).collect())
}

/// Prove that every copied stream is bit-identical: packet hashes of the target's streams (with
/// the mux's stream selection) against the output's streams minus the new track. Streams the mux
/// converts (`mov_text`, disc PCM) are skipped. Reads both files completely.
pub fn integrity(tools: &Tools, target: &MediaInfo, output: &Path, progress: &dyn Progress) -> Result<Check> {
    progress.stage("integrity: hashing target streams");
    let mut tmap = crate::mux::target_map_args(target);
    tmap.truncate(tmap.iter().position(|a| a == "-c").unwrap_or(tmap.len()));
    tmap.extend(["-c".into(), "copy".into()]);
    let a = stream_hashes(tools, &target.path, &tmap)?;
    progress.stage("integrity: hashing output streams");
    let omap: Vec<String> = ["-map", "0", "-map", &format!("-0:a:{}", target.audio.len()), "-c", "copy"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    let b = stream_hashes(tools, output, &omap)?;
    let converted = |h: &str| {
        h.starts_with("s,") && target.subtitles.iter().any(|s| s.codec == "mov_text")
            || h.starts_with("a,") && target.audio.iter().any(|t| ["pcm_dvd", "pcm_bluray"].contains(&t.codec.as_str()))
    };
    let compared: Vec<(&String, &String)> = a.iter().zip(&b).filter(|(x, _)| !converted(x)).collect();
    let same = a.len() == b.len() && compared.iter().all(|(x, y)| x == y);
    Ok(Check {
        name: "integrity".into(),
        pass: same,
        detail: if same {
            format!("{} copied streams bit-identical", compared.len())
        } else {
            format!("stream hashes differ ({} target vs {} output streams)", a.len(), b.len())
        },
    })
}
