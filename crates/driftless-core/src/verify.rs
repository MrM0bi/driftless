//! Verify a muxed output: re-measure every added audio track against the target's reference track
//! along the whole runtime, and check the container (tracks, tags, duration, interleaving).

use crate::analyze::{AnalyzeOptions, Probe, ResidualStats, fine_probes, probe_features, residual_stats};
use crate::decode;
use crate::plan::{Kind, Plan, Source, TrackId};
use crate::probe::{MediaInfo, probe};
use crate::{Progress, Tools, lang};
use anyhow::{Context, Result};
use serde::Serialize;
use std::path::Path;

#[derive(Clone, Debug, Serialize)]
pub struct Check {
    pub name: String,
    pub pass: bool,
    pub detail: String,
}

/// Sync measurement of one added audio track.
#[derive(Clone, Debug, Serialize)]
pub struct TrackCheck {
    /// e.g. `D1:a0 ger`.
    pub label: String,
    /// Audio index in the output.
    pub output_track: usize,
    /// Offset the track is expected to have (its donor's nudge).
    pub expected_offset: f64,
    /// Enough confident probes to judge the sync.
    pub measured: bool,
    /// Measured and in sync.
    pub pass: bool,
    pub detail: String,
    pub stats: ResidualStats,
    /// Confident probes off by more than the threshold, worst first (at most 10).
    pub worst: Vec<Probe>,
    pub probes: Vec<Probe>,
}

/// Outcome of a verification.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Verdict {
    /// Every check passes and every added track measured in sync.
    Pass,
    /// Every check passes and no track measured out of sync, but at least one track had too few
    /// confident probes to judge (the releases share too little sound). The output is kept.
    Unverified,
    Fail,
}

impl Verdict {
    /// From the container checks and the per-track sync checks.
    pub fn of(checks: &[Check], tracks: &[TrackCheck]) -> Verdict {
        let measured_ok = tracks.iter().all(|t| t.pass || !t.measured);
        if !checks.iter().all(|c| c.pass) || !measured_ok {
            Verdict::Fail
        } else if tracks.iter().all(|t| t.measured) {
            Verdict::Pass
        } else {
            Verdict::Unverified
        }
    }

    /// `PASS`, `UNVERIFIED`, `FAIL`.
    pub fn word(self) -> &'static str {
        match self {
            Verdict::Pass => "PASS",
            Verdict::Unverified => "UNVERIFIED",
            Verdict::Fail => "FAIL",
        }
    }

    /// CLI exit code: 0 pass, 3 unverified, 2 fail.
    pub fn exit_code(self) -> i32 {
        match self {
            Verdict::Pass => 0,
            Verdict::Unverified => 3,
            Verdict::Fail => 2,
        }
    }

    /// The output is kept under its name (pass or unverified).
    pub fn keeps(self) -> bool {
        self != Verdict::Fail
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct Verification {
    pub verdict: Verdict,
    /// `verdict == Pass`.
    pub pass: bool,
    pub threshold_ms: f64,
    pub checks: Vec<Check>,
    pub tracks: Vec<TrackCheck>,
}

/// A track is measurable with at least this many confident probes, found in at least this share
/// of the film's `COVERAGE_WINDOW`-second stretches.
pub const MIN_CONFIDENT: usize = 20;
pub const MIN_COVERAGE: f64 = 0.75;
pub const COVERAGE_WINDOW: f64 = 600.0;

/// Share of the `COVERAGE_WINDOW` stretches of `[0, duration]` holding a confident probe.
pub fn coverage(probes: &[Probe], duration: f64) -> f64 {
    let n = (duration / COVERAGE_WINDOW).ceil().max(1.0) as usize;
    let mut hit = vec![false; n];
    for p in probes.iter().filter(|p| p.confident) {
        let k = (p.target_time / COVERAGE_WINDOW).floor();
        if k >= 0.0 && (k as usize) < n {
            hit[k as usize] = true;
        }
    }
    hit.iter().filter(|h| **h).count() as f64 / n as f64
}

/// Minimum share of confident probes within the threshold.
pub const MIN_WITHIN: f64 = 0.90;
/// Largest time distance between an added-track packet and the video packets around it in the
/// file. Players read sequentially; audio far from its video makes some TVs stall or seek.
pub const MAX_INTERLEAVE: f64 = 2.0;

/// An added audio track to measure.
#[derive(Clone, Debug)]
pub struct ExpectedAudio {
    pub label: String,
    pub output_track: usize,
    /// Target audio track to measure against.
    pub ref_track: usize,
    pub language: Option<String>,
    pub offset: f64,
    /// Extra expected offset from a target time on (per-segment nudges): `(start, extra)`.
    pub extra: Vec<(f64, f64)>,
}

impl ExpectedAudio {
    fn extra_at(&self, t: f64) -> f64 {
        self.extra.iter().rev().find(|e| t >= e.0).map(|e| e.1).unwrap_or(0.0)
    }
}

/// What the output should contain.
#[derive(Clone, Debug)]
pub struct Expected {
    pub audio_tracks: usize,
    pub sub_tracks: usize,
    pub new_audio: Vec<ExpectedAudio>,
    /// Output subtitle index and language of every added subtitle track.
    pub new_subs: Vec<(usize, Option<String>)>,
}

impl Expected {
    pub fn from_plan(plan: &Plan) -> Self {
        let mut new_audio = Vec::new();
        for (i, dp) in plan.donors.iter().enumerate() {
            for a in &dp.audio {
                new_audio.push(ExpectedAudio {
                    label: format!("D{}:a{} {}", i + 1, a.track, a.language.as_deref().unwrap_or("und")),
                    output_track: plan.output_audio_index(i, a.track).unwrap_or(usize::MAX),
                    ref_track: dp.target_ref_track,
                    language: a.language.clone(),
                    offset: dp.nudge,
                    extra: dp
                        .segments
                        .iter()
                        .zip(dp.segment_nudges.iter().chain(std::iter::repeat(&0.0)))
                        .map(|(s, e)| (s.start, *e))
                        .collect(),
                });
            }
        }
        let mut new_subs = Vec::new();
        for (i, dp) in plan.donors.iter().enumerate() {
            for s in &dp.subs {
                let id = TrackId::new(Source::Donor(i), Kind::Subtitle, s.track);
                new_subs.push((plan.output_index(id).unwrap_or(usize::MAX), s.language.clone()));
            }
        }
        Expected { audio_tracks: plan.audio_count(), sub_tracks: plan.sub_count(), new_audio, new_subs }
    }
}

pub fn verify(
    tools: &Tools,
    output: &Path,
    target: &MediaInfo,
    exp: &Expected,
    threshold_ms: f64,
    cache: Option<&Path>,
    progress: &dyn Progress,
) -> Result<Verification> {
    progress.stage("verifying: container");
    let out = probe(tools, output)?;
    let mut checks = Vec::new();
    checks.push(Check {
        name: "tracks".into(),
        pass: out.audio.len() == exp.audio_tracks && out.subtitles.len() == exp.sub_tracks,
        detail: format!(
            "{} audio, {} subtitles (expected {} and {})",
            out.audio.len(),
            out.subtitles.len(),
            exp.audio_tracks,
            exp.sub_tracks
        ),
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
    let norm = |l: Option<&str>| l.and_then(lang::normalize).map(|l| l.bib.to_string());
    let mut tags = Vec::new();
    let mut tags_ok = true;
    for e in &exp.new_audio {
        let got = out.audio.get(e.output_track).and_then(|a| a.language.clone());
        tags_ok &= got == norm(e.language.as_deref());
        tags.push(format!("a{} {}", e.output_track, got.as_deref().unwrap_or("und")));
    }
    for (i, l) in &exp.new_subs {
        let got = out.subtitles.get(*i).and_then(|s| s.language.clone());
        tags_ok &= got == norm(l.as_deref());
        tags.push(format!("s{i} {}", got.as_deref().unwrap_or("und")));
    }
    checks.push(Check { name: "language tags".into(), pass: tags_ok, detail: tags.join(", ") });
    let dur_ok = (out.duration - target.duration).abs() < 2.0;
    checks.push(Check {
        name: "duration".into(),
        pass: dur_ok,
        detail: format!("{:.2} s output vs {:.2} s target", out.duration, target.duration),
    });
    if !exp.new_audio.is_empty() {
        progress.stage("verifying: interleaving");
        let idx: Vec<usize> =
            exp.new_audio.iter().filter_map(|e| out.audio.get(e.output_track).map(|a| a.index)).collect();
        checks.push(interleave(tools, &out, &idx)?);
    }

    let mut tracks = Vec::new();
    for e in &exp.new_audio {
        tracks.push(measure(tools, output, &out, target, e, threshold_ms, cache, progress)?);
    }
    let verdict = Verdict::of(&checks, &tracks);
    Ok(Verification { verdict, pass: verdict == Verdict::Pass, threshold_ms, checks, tracks })
}

/// Re-measure one added track against the target reference along the whole runtime.
#[allow(clippy::too_many_arguments)]
fn measure(
    tools: &Tools,
    output: &Path,
    out: &MediaInfo,
    target: &MediaInfo,
    e: &ExpectedAudio,
    threshold_ms: f64,
    cache: Option<&Path>,
    progress: &dyn Progress,
) -> Result<TrackCheck> {
    if e.output_track >= out.audio.len() {
        anyhow::bail!("{} has no audio track {}", output.display(), e.output_track);
    }
    progress.stage("verifying: target reference audio");
    let env_ref = decode::envelope(
        tools,
        &target.path,
        target.audio.get(e.ref_track).context("target has no such reference track")?,
        target.duration,
        cache,
        progress,
    )?;
    progress.stage(&format!("verifying: {}", e.label));
    let env_new = decode::envelope(tools, output, &out.audio[e.output_track], out.duration, None, progress)?;
    let opts = AnalyzeOptions {
        search_margin: 1.0,
        wide_margin: 0.0,
        tolerance: threshold_ms / 1000.0,
        ..AnalyzeOptions::default()
    };
    let features = probe_features(&env_ref, &env_new, 1.0);
    let mut probes = fine_probes(&features, 1.0, -e.offset, &opts, progress);
    for p in probes.iter_mut() {
        // A per-segment nudge shows up as that segment's residual; it is intended.
        p.residual += e.extra_at(p.target_time);
        p.segment_residual = p.residual;
        p.inlier = p.confident && p.residual.abs() <= opts.tolerance;
    }
    let stats = residual_stats(&probes, opts.tolerance, |p| p.residual);
    // Measurable: enough confident probes, spread over the film (not a share of all probes: The
    // Two Towers had 15 % confident, in every 10-minute stretch, and those were in sync).
    let coverage = coverage(&probes, target.duration);
    let enough = stats.confident >= MIN_CONFIDENT && coverage >= MIN_COVERAGE;
    let synced = stats.within_tolerance >= MIN_WITHIN && stats.median_abs_ms <= threshold_ms / 2.0;
    let detail = if enough {
        format!(
            "{:.0}% within {threshold_ms:.0} ms, median {:.1} ms, p95 {:.1} ms, max {:.1} ms ({} of {} probes)",
            stats.within_tolerance * 100.0,
            stats.median_abs_ms,
            stats.p95_abs_ms,
            stats.max_abs_ms,
            stats.confident,
            stats.probes
        )
    } else {
        format!(
            "not measurable: {} of {} probes confident, in {:.0}% of the film's 10-minute stretches \
             (too little shared sound to judge the sync)",
            stats.confident,
            stats.probes,
            coverage * 100.0
        )
    };
    let mut worst: Vec<Probe> =
        probes.iter().filter(|p| p.confident && p.residual.abs() * 1000.0 > threshold_ms).cloned().collect();
    worst.sort_by(|a, b| b.residual.abs().total_cmp(&a.residual.abs()));
    worst.truncate(10);
    Ok(TrackCheck {
        label: e.label.clone(),
        output_track: e.output_track,
        expected_offset: e.offset,
        measured: enough,
        pass: enough && synced,
        detail,
        stats,
        worst,
        probes,
    })
}

/// Read packet positions in a few windows of the output and find the largest time distance
/// between a packet of the `streams` (global indices) and the video packet before it in the file.
pub fn interleave(tools: &Tools, out: &MediaInfo, streams: &[usize]) -> Result<Check> {
    let Some(video) = out.video.as_ref().map(|v| v.index) else {
        return Ok(Check { name: "interleaving".into(), pass: true, detail: "no video".into() });
    };
    let windows: Vec<String> = [0.1, 0.35, 0.6, 0.85].iter().map(|f| format!("{:.1}%+8", out.duration * f)).collect();
    let mut cmd = tools.ffprobe();
    cmd.args(["-v", "error", "-read_intervals", &windows.join(",")])
        .args(["-show_entries", "packet=stream_index,pts_time,dts_time,pos", "-of", "csv=p=0"])
        .arg(&out.path);
    let text = String::from_utf8_lossy(&crate::tools::run_capture(&mut cmd)?).into_owned();
    let (worst, n) = interleave_lag(&text, video, streams);
    let pass = n > 0 && worst <= MAX_INTERLEAVE;
    Ok(Check {
        name: "interleaving".into(),
        pass,
        detail: if n == 0 {
            "no packets of the new tracks found".into()
        } else {
            format!("new tracks within {worst:.2} s of the video around them ({n} packets checked)")
        },
    })
}

/// `(max lag, packets checked)` from ffprobe CSV lines `stream_index,pts_time,dts_time,pos`.
fn interleave_lag(csv: &str, video: usize, streams: &[usize]) -> (f64, usize) {
    let mut pk: Vec<(u64, usize, f64)> = csv
        .lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split(',').collect();
            let idx: usize = f.first()?.trim().parse().ok()?;
            let t: f64 = f.get(2).and_then(|x| x.trim().parse().ok()).or_else(|| f.get(1)?.trim().parse().ok())?;
            let pos: u64 = f.get(3)?.trim().parse().ok()?;
            Some((pos, idx, t))
        })
        .collect();
    pk.sort_by_key(|p| p.0);
    let (mut last_video, mut worst, mut n) = (None::<f64>, 0f64, 0usize);
    for (_, idx, t) in pk {
        if idx == video {
            last_video = Some(t);
        } else if streams.contains(&idx) {
            if let Some(v) = last_video {
                worst = worst.max((t - v).abs());
                n += 1;
            }
        }
    }
    (worst, n)
}

/// Packet hashes per stream (`ffmpeg -f streamhash`), with the given stream selection.
fn stream_hashes(tools: &Tools, path: &Path, map: &[String]) -> Result<Vec<String>> {
    let mut cmd = tools.ffmpeg();
    cmd.arg("-i").arg(path).args(map).args(["-f", "streamhash", "-hash", "md5", "pipe:1"]);
    let out = crate::tools::run_capture(&mut cmd)?;
    Ok(String::from_utf8_lossy(&out).lines().map(|l| l.split_once(',').map_or(l, |x| x.1).to_string()).collect())
}

/// Prove that every copied stream is bit-identical: packet hashes of the kept target streams
/// against the output's streams without the added tracks. Streams the mux converts (`mov_text`,
/// disc PCM) are skipped. Reads both files completely.
pub fn integrity(
    tools: &Tools,
    plan: &Plan,
    target: &MediaInfo,
    output: &Path,
    progress: &dyn Progress,
) -> Result<Check> {
    let map = |audio: &mut dyn Iterator<Item = usize>, subs: &mut dyn Iterator<Item = usize>| -> Vec<String> {
        let mut m: Vec<String> = vec!["-map".into(), "0:V?".into()];
        m.extend(audio.flat_map(|a| ["-map".to_string(), format!("0:a:{a}")]));
        m.extend(subs.flat_map(|s| ["-map".to_string(), format!("0:s:{s}")]));
        m.extend(["-c".into(), "copy".into()]);
        m
    };
    progress.stage("integrity: hashing target streams");
    let a = stream_hashes(
        tools,
        &target.path,
        &map(&mut plan.target_audio.iter().copied(), &mut plan.target_subs.iter().copied()),
    )?;
    progress.stage("integrity: hashing output streams");
    // The kept tracks in the output, in the same sequence (they may sit elsewhere when reordered).
    let at = |kind: Kind, k: usize| plan.output_index(TrackId::new(Source::Target, kind, k)).unwrap_or(usize::MAX);
    let b = stream_hashes(
        tools,
        output,
        &map(
            &mut plan.target_audio.iter().map(|&k| at(Kind::Audio, k)),
            &mut plan.target_subs.iter().map(|&k| at(Kind::Subtitle, k)),
        ),
    )?;
    let video = usize::from(target.video.is_some());
    let converted = |i: usize| {
        let ai = i.checked_sub(video);
        let si = ai.and_then(|x| x.checked_sub(plan.target_audio.len()));
        match (ai, si) {
            (Some(x), None) => ["pcm_dvd", "pcm_bluray"].contains(&target.audio[plan.target_audio[x]].codec.as_str()),
            (_, Some(y)) => target.subtitles[plan.target_subs[y]].codec == "mov_text",
            _ => false,
        }
    };
    let compared = a.iter().zip(&b).enumerate().filter(|(i, _)| !converted(*i)).count();
    let same = a.len() == b.len() && a.iter().zip(&b).enumerate().all(|(i, (x, y))| converted(i) || x == y);
    Ok(Check {
        name: "integrity".into(),
        pass: same,
        detail: if same {
            format!("{compared} copied streams bit-identical")
        } else {
            format!("stream hashes differ ({} target vs {} output streams)", a.len(), b.len())
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expects_per_segment_nudges() {
        let e = ExpectedAudio {
            label: String::new(),
            output_track: 1,
            ref_track: 0,
            language: None,
            offset: 0.04,
            extra: vec![(0.0, 0.0), (100.0, -0.02), (200.0, 0.0)],
        };
        assert_eq!(e.extra_at(50.0), 0.0);
        assert_eq!(e.extra_at(150.0), -0.02);
        assert_eq!(e.extra_at(250.0), 0.0);
    }

    #[test]
    fn measures_interleave_lag_by_file_position() {
        // stream 0 video, 1 old audio, 2 new audio; new audio at pos 300 sits after video at 4.0 s.
        let csv = "0,4.000,4.000,100\n1,4.010,4.010,200\n2,5.500,5.500,300\n0,4.040,4.040,400\n2,4.100,4.100,500\n";
        let (lag, n) = interleave_lag(csv, 0, &[2]);
        assert_eq!(n, 2);
        assert!((lag - 1.5).abs() < 1e-9);
    }

    fn track(measured: bool, pass: bool) -> TrackCheck {
        TrackCheck {
            label: String::new(),
            output_track: 1,
            expected_offset: 0.0,
            measured,
            pass,
            detail: String::new(),
            stats: ResidualStats::default(),
            worst: vec![],
            probes: vec![],
        }
    }

    #[test]
    fn coverage_counts_ten_minute_stretches() {
        let probe = |t: f64, confident: bool| Probe {
            donor_time: t,
            target_time: t,
            offset: 0.0,
            residual: 0.0,
            segment_residual: 0.0,
            r: 0.5,
            ratio: 2.0,
            confident,
            inlier: confident,
            feature: Default::default(),
        };
        // 40 minutes: stretches 0, 1 and 3 have a confident probe, stretch 2 only an unsure one.
        let p = vec![probe(30.0, true), probe(700.0, true), probe(1300.0, false), probe(2000.0, true)];
        assert!((coverage(&p, 2400.0) - 0.75).abs() < 1e-9);
        // Everything inside the credits: little coverage however many probes.
        let credits: Vec<Probe> = (0..300).map(|k| probe(13000.0 + k as f64 * 3.0, true)).collect();
        assert!(coverage(&credits, 14000.0) < 0.15);
    }

    #[test]
    fn unmeasurable_tracks_make_the_output_unverified() {
        let ok = vec![Check { name: "tracks".into(), pass: true, detail: String::new() }];
        let bad = vec![Check { name: "tracks".into(), pass: false, detail: String::new() }];
        assert_eq!(Verdict::of(&ok, &[track(true, true)]), Verdict::Pass);
        assert_eq!(Verdict::of(&ok, &[track(true, true), track(false, false)]), Verdict::Unverified);
        assert_eq!(Verdict::of(&ok, &[track(true, false), track(false, false)]), Verdict::Fail);
        assert_eq!(Verdict::of(&bad, &[track(false, false)]), Verdict::Fail);
        assert!(Verdict::Unverified.keeps() && !Verdict::Fail.keeps());
    }
}
