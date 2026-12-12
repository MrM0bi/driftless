//! Find how the donor's audio maps onto the target timeline.
//!
//! 1. Envelopes of a target reference track and a donor track ([`crate::decode`]).
//! 2. Coarse global search per speed candidate (100 Hz envelopes, whole-target search, no manual
//!    pre-alignment): the candidate whose windows agree on one offset wins.
//! 3. Fine probes (1 kHz envelopes) every few seconds along the donor, searched in a small window
//!    around the coarse line.
//! 4. Robust fit (RANSAC) of the residuals: constant offset, or a slope when the speed is not one
//!    of the known conversions. Level shifts in the residual are reported as segments.

use crate::decode::{self, ENV_RATE, Envelope};
use crate::features::{decimate, detrend, warp};
use crate::fit::{self, DriftMode, Obs, Pt};
use crate::plan::{Speed, known_speeds};
use crate::probe::{AudioStream, MediaInfo};
use crate::xcorr::{self, Searcher};
use crate::{Progress, Rational, Tools};
use anyhow::{Result, bail};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

const COARSE_DECIM: usize = 10;
const COARSE_RATE: f64 = ENV_RATE / COARSE_DECIM as f64;
/// Residual drift over the whole runtime still attributed to edit steps rather than speed.
const MAX_STEP_DRIFT: f64 = 0.25;

#[derive(Clone, Debug)]
pub struct AnalyzeOptions {
    /// Target audio track used as reference (default: first; prefers the donor-ref language).
    pub target_track: Option<usize>,
    /// Donor track that will be added (default: first language the target lacks). Edit steps are
    /// cut at quiet points of this track.
    pub dub_track: Option<usize>,
    /// Donor audio track used for analysis (default: same language as the target track, else the dub).
    pub ref_track: Option<usize>,
    /// Seconds between fine probes.
    pub probe_step: f64,
    /// Fine probe window length (seconds).
    pub probe_window: f64,
    /// Fine search range around the coarse line (± seconds).
    pub search_margin: f64,
    /// Second, wider search (± seconds) for probes the fine search could not place: finds scenes
    /// cut from or added to one release. 0 disables it.
    pub wide_margin: f64,
    /// Number of coarse windows per candidate, and their length (seconds).
    pub coarse_windows: usize,
    pub coarse_window: f64,
    /// Skip candidate search and use this speed.
    pub force_speed: Option<Rational>,
    /// Minimum Pearson r and peak ratio for a fine probe to count.
    pub min_r: f64,
    pub min_ratio: f64,
    /// Inlier tolerance of the line fit and step tolerance of the segmentation (seconds).
    pub tolerance: f64,
    pub cache_dir: Option<PathBuf>,
    /// Place uncertain cut scenes by matching the pictures (when both files have video).
    pub video_gaps: bool,
    /// How the probes are split into segments.
    pub seg: SegmentOptions,
}

/// How eagerly the probes are split into segments (`--sensitivity`, `--drift` and the advanced
/// settings). Changing these needs no new probes: [`resegment`].
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SegmentOptions {
    /// 0 = one offset for the whole film ... 1 = follow every change the probes show.
    pub sensitivity: f64,
    /// Drift (a slowly changing offset) inside a segment.
    pub drift: DriftMode,
    /// Fewest supported probes a segment needs.
    pub min_probes: usize,
    /// Shortest segment (seconds).
    pub min_length: f64,
}

impl Default for SegmentOptions {
    fn default() -> Self {
        SegmentOptions { sensitivity: 0.5, drift: DriftMode::Auto, min_probes: 3, min_length: 30.0 }
    }
}

impl SegmentOptions {
    /// Penalty per segment in units of squared noise, for `n` probes: 10 ln n at sensitivity 0.5,
    /// a hundredfold range across the slider; infinite at 0 (one segment).
    pub fn penalty(&self, n: usize) -> f64 {
        if self.sensitivity <= 0.0 {
            return f64::INFINITY;
        }
        10.0 * 10f64.powf((0.5 - self.sensitivity.min(1.0)) * 2.0) * (n.max(2) as f64).ln()
    }
}

impl Default for AnalyzeOptions {
    fn default() -> Self {
        AnalyzeOptions {
            target_track: None,
            dub_track: None,
            ref_track: None,
            probe_step: 10.0,
            probe_window: 15.0,
            search_margin: 2.0,
            wide_margin: 300.0,
            coarse_windows: 24,
            coarse_window: 60.0,
            force_speed: None,
            min_r: 0.25,
            min_ratio: 1.15,
            tolerance: 0.03,
            cache_dir: decode::default_cache_dir(),
            video_gaps: true,
            seg: SegmentOptions::default(),
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct TrackSel {
    pub path: PathBuf,
    pub track: usize,
    pub description: String,
}

/// Result of the coarse search for one speed candidate.
#[derive(Clone, Debug, Serialize)]
pub struct Candidate {
    pub speed: Rational,
    pub label: String,
    /// Derived from the two frame rates.
    pub from_fps: bool,
    /// Coarse windows agreeing on the offset, out of `windows`.
    pub agreeing: usize,
    pub windows: usize,
    pub score: f64,
    pub offset: f64,
}

/// One fine measurement.
#[derive(Clone, Debug, Serialize)]
pub struct Probe {
    /// Window centre on the donor's own timeline (seconds).
    pub donor_time: f64,
    /// Matching position on the target timeline (seconds).
    pub target_time: f64,
    /// `target_time - donor_time`: the raw offset curve.
    pub offset: f64,
    /// Deviation from the fitted linear model (seconds).
    pub residual: f64,
    /// Deviation from the segmented model (seconds).
    pub segment_residual: f64,
    pub r: f64,
    pub ratio: f64,
    pub confident: bool,
    pub inlier: bool,
    /// Envelope that placed the probe.
    pub feature: Feature,
}

/// Which envelope a fine probe was measured on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Feature {
    /// The whole mix (sharp, 2 ms).
    #[default]
    Mix,
    /// Left minus right (dialogue cancelled, 20 ms): for windows the mix cannot place.
    Side,
}

/// Detrended envelope pairs `(target, donor)` for the fine probes, the mix first; the side pair
/// only when both tracks have one. The donor's are warped by `speed`.
pub(crate) fn probe_features(
    t: &decode::Envelope,
    d: &decode::Envelope,
    speed: f64,
) -> Vec<(Feature, Vec<f32>, Vec<f32>)> {
    let mut f = vec![(Feature::Mix, detrend(&t.data, 250), warp(&detrend(&d.data, 250), speed))];
    if let (Some(ts), Some(ds)) = (&t.side, &d.side) {
        f.push((Feature::Side, detrend(ts, 250), warp(&detrend(ds, 250), speed)));
    }
    f
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct ResidualStats {
    pub probes: usize,
    pub confident: usize,
    pub inliers: usize,
    /// Over confident probes, milliseconds.
    pub median_abs_ms: f64,
    pub p95_abs_ms: f64,
    pub max_abs_ms: f64,
    /// Share of confident probes within the tolerance.
    pub within_tolerance: f64,
}

/// A run of probes sharing one offset line, on the target timeline.
#[derive(Clone, Debug, Serialize)]
pub struct Segment {
    pub start: f64,
    pub end: f64,
    /// Offset (seconds) at `start`, relative to the stretched donor: `target = donor / speed +
    /// offset`.
    pub offset: f64,
    /// Change of the offset per second of target time (0: constant); `at` gives the offset at a
    /// time inside the segment.
    pub drift: f64,
    pub probes: usize,
    /// Target times of the first and last probe measured at this offset.
    pub first_probe: f64,
    pub last_probe: f64,
    /// Where the audio says the step is (before moving it to a quiet spot or a picture cut).
    pub located: f64,
}

impl Segment {
    /// Offset at target time `t`.
    pub fn at(&self, t: f64) -> f64 {
        self.offset + self.drift * (t - self.start)
    }

    /// Move the start, keeping the offset line.
    pub fn set_start(&mut self, t: f64) {
        self.offset = self.at(t);
        self.start = t;
    }

    /// Target time where stretched-donor time `u` plays (`t - at(t) = u`).
    pub fn target_of(&self, u: f64) -> f64 {
        (u + self.offset - self.drift * self.start) / (1.0 - self.drift)
    }
}

/// Where the gap comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum GapKind {
    /// Before the donor's first sample.
    Lead,
    /// Content the target has and the donor lacks (a scene cut from the donor).
    Cut,
    /// After the donor's last sample.
    Tail,
}

/// A stretch of the target timeline the dub has no audio for.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Gap {
    pub start: f64,
    pub end: f64,
    pub kind: GapKind,
    /// ± seconds the position is uncertain (little shared sound at the edges); 0 for lead/tail.
    #[serde(default)]
    pub uncertainty: f64,
    /// Placed by matching the donor's picture to the target's (frame-accurate).
    #[serde(default)]
    pub by_video: bool,
    /// Level of the dub relative to the original around this gap (dB): the original audio that
    /// fills it is matched to the dub next to it. `None`: the film-wide `fill_gain_db` applies.
    #[serde(default)]
    pub gain_db: Option<f64>,
}

#[derive(Clone, Debug, Serialize)]
pub struct Analysis {
    pub target: TrackSel,
    /// Donor track the measurement ran on.
    pub donor: TrackSel,
    /// Donor track that gets added.
    pub dub: TrackSel,
    pub target_fps: Option<Rational>,
    pub donor_fps: Option<Rational>,
    pub target_duration: f64,
    pub donor_duration: f64,
    pub candidates: Vec<Candidate>,
    pub speed: Speed,
    /// Linear model: `target_time = donor_time / speed.factor + offset`.
    pub offset: f64,
    pub probes: Vec<Probe>,
    /// Residuals against the segmented model (what `mux` uses by default).
    pub stats: ResidualStats,
    /// Residuals against the single linear model.
    pub linear_stats: ResidualStats,
    pub segments: Vec<Segment>,
    /// Stretches without dub audio, longer than `GAP_MIN`.
    pub gaps: Vec<Gap>,
    /// Level of the dub relative to the target reference track (dB), measured where both play;
    /// used to match the original audio filled into gaps.
    pub fill_gain_db: f64,
    pub warnings: Vec<String>,
    /// The settings the segments were made with.
    pub seg: SegmentOptions,
    /// Warnings of the measurement (kept when only the segments are made again).
    #[serde(skip)]
    pub measure_warnings: Vec<String>,
}

/// Pick the target reference track: explicit, else default-flagged, else first.
pub fn pick_target_track(t: &MediaInfo, explicit: Option<usize>) -> Result<usize> {
    if t.audio.is_empty() {
        bail!("target {} has no audio track", t.path.display());
    }
    if let Some(i) = explicit {
        if i >= t.audio.len() {
            bail!("target has {} audio tracks, --target-track {i} is out of range", t.audio.len());
        }
        return Ok(i);
    }
    Ok(t.audio.iter().find(|a| a.default).map(|a| a.order).unwrap_or(0))
}

/// Target reference when none is chosen: a track in a language the donor also has (original
/// against original correlates best), preferring the default-flagged one; else the default-flagged
/// or first track.
pub fn pick_reference_pair(t: &MediaInfo, d: &MediaInfo) -> Result<usize> {
    let shared =
        |a: &&AudioStream| a.language.as_ref().is_some_and(|l| d.audio.iter().any(|x| x.language.as_ref() == Some(l)));
    let fallback = pick_target_track(t, None)?;
    Ok(t.audio
        .iter()
        .filter(shared)
        .find(|a| a.default)
        .or_else(|| t.audio.iter().find(shared))
        .map(|a| a.order)
        .unwrap_or(fallback))
}

/// The dub to add: explicit, else the first donor track whose language the target lacks, else
/// the first untagged track, else track 0.
pub fn pick_dub_track(t: &MediaInfo, d: &MediaInfo, explicit: Option<usize>) -> Result<usize> {
    if d.audio.is_empty() {
        bail!("donor {} has no audio track", d.path.display());
    }
    if let Some(i) = explicit {
        if i >= d.audio.len() {
            bail!("donor has {} audio tracks, --donor-track {i} is out of range", d.audio.len());
        }
        return Ok(i);
    }
    let have: Vec<&str> = t.audio.iter().filter_map(|a| a.language.as_deref()).collect();
    let new = |a: &&AudioStream| a.language.as_deref().is_some_and(|l| !have.contains(&l));
    Ok(d.audio.iter().find(new).or_else(|| d.audio.iter().find(|a| a.language.is_none())).map(|a| a.order).unwrap_or(0))
}

/// Donor track for analysis: one in the target reference's language (original vs original gives
/// the sharpest correlation), else the dub itself.
fn pick_donor_ref(t_ref: &AudioStream, d: &MediaInfo, dub: usize) -> usize {
    match &t_ref.language {
        Some(l) => d.audio.iter().find(|a| a.language.as_ref() == Some(l)).map(|a| a.order).unwrap_or(dub),
        None => dub,
    }
}

/// Candidate speed factors: the frame-rate ratio first, then the known conversions.
pub fn speed_candidates(target_fps: Option<Rational>, donor_fps: Option<Rational>) -> Vec<(Rational, String, bool)> {
    let mut out: Vec<(Rational, String, bool)> = Vec::new();
    if let (Some(t), Some(d)) = (target_fps, donor_fps) {
        let r = t / d;
        let label = known_speeds()
            .into_iter()
            .find(|(k, _)| *k == r)
            .map(|(_, l)| l.to_string())
            .unwrap_or_else(|| format!("{d} -> {t} fps"));
        out.push((r, label, true));
    }
    for (r, l) in known_speeds() {
        if !out.iter().any(|(k, _, _)| *k == r) {
            out.push((r, l.to_string(), false));
        }
    }
    out
}

pub fn analyze(
    tools: &Tools,
    target: &MediaInfo,
    donor: &MediaInfo,
    opts: &AnalyzeOptions,
    progress: &dyn Progress,
) -> Result<Analysis> {
    let t_track = match opts.target_track {
        Some(_) => pick_target_track(target, opts.target_track)?,
        None => pick_reference_pair(target, donor)?,
    };
    let dub = pick_dub_track(target, donor, opts.dub_track)?;
    let d_track = match opts.ref_track {
        Some(i) => pick_dub_track(target, donor, Some(i))?,
        None => pick_donor_ref(&target.audio[t_track], donor, dub),
    };
    let cache = opts.cache_dir.as_deref();

    progress.stage("decoding target audio");
    let env_t = decode::envelope(tools, &target.path, &target.audio[t_track], target.duration, cache, progress)?;
    progress.stage("decoding donor audio");
    let env_d = decode::envelope(tools, &donor.path, &donor.audio[d_track], donor.duration, cache, progress)?;

    let mut warnings = Vec::new();
    let candidates_in: Vec<(Rational, String, bool)> = match opts.force_speed {
        Some(r) => vec![(r, "forced".into(), false)],
        None => speed_candidates(target.fps(), donor.fps()),
    };

    progress.stage("searching offset and speed");
    let mut candidates = coarse_search(&env_t, &env_d, &candidates_in, opts);
    candidates.sort_by(|a, b| b.score.total_cmp(&a.score));
    let best = candidates[0].clone();
    if best.agreeing < 3 {
        bail!(
            "no consistent match between target and donor ({} of {} windows agree at best); \
             are these releases of the same film, and do they share a soundtrack?",
            best.agreeing,
            best.windows
        );
    }
    if let Some(fps_cand) = candidates.iter().find(|c| c.from_fps) {
        if fps_cand.speed != best.speed {
            warnings.push(format!(
                "frame rates suggest speed {} but the audio says {}; using the measurement",
                fps_cand.speed, best.speed
            ));
        }
    }

    progress.stage("measuring fine offsets");
    let s = best.speed.to_f64();
    let features = probe_features(&env_t, &env_d, s);
    let mut probes = fine_probes(&features, s, best.offset, opts, progress);

    // Robust line on the residuals (target time vs deviation from the coarse line).
    let pts: Vec<Pt> =
        probes.iter().filter(|p| p.confident).map(|p| Pt { x: p.target_time, y: p.residual, w: p.r }).collect();
    if pts.len() < 3 {
        bail!("only {} confident fine probes; cannot fit a sync model", pts.len());
    }
    let (flat, _, flat_w) = fit::ransac(&pts, opts.tolerance, false).unwrap();
    let (sloped, _, sloped_w) = fit::ransac(&pts, opts.tolerance, true).unwrap();
    let span = target.duration.max(env_t.duration());
    // The candidates are exact conversions; a residual slope is usually edit steps tilting the
    // fit, not a different speed. Take it only for real drift (beyond MAX_STEP_DRIFT over the
    // runtime) that explains clearly more probes.
    let use_slope = (sloped.slope * span).abs() > MAX_STEP_DRIFT && sloped_w > flat_w * 1.15;
    let line = if use_slope { sloped } else { flat };

    // target = u + b + c0 + c1*target  with u = donor/s  =>  target = (u + b + c0) / (1 - c1)
    let (speed, offset) = if use_slope {
        let k = 1.0 - line.slope;
        warnings.push(format!("speed is not a standard conversion: measured {:.6}", s * k));
        (Speed { factor: s * k, exact: None }, (best.offset + line.intercept) / k)
    } else {
        (Speed::exact(best.speed), best.offset + line.intercept)
    };

    for p in probes.iter_mut() {
        p.residual = p.target_time - (p.donor_time / speed.factor + offset);
    }
    let fd = if use_slope { warp(&detrend(&env_d.data, 250), speed.factor) } else { features[0].2.clone() };
    let env_dub = if dub == d_track {
        env_d
    } else {
        progress.stage("decoding dub track");
        decode::envelope(tools, &donor.path, &donor.audio[dub], donor.duration, cache, progress)?
    };
    let mut a = Analysis {
        target: TrackSel { path: target.path.clone(), track: t_track, description: target.audio[t_track].describe() },
        donor: TrackSel { path: donor.path.clone(), track: d_track, description: donor.audio[d_track].describe() },
        dub: TrackSel { path: donor.path.clone(), track: dub, description: donor.audio[dub].describe() },
        target_fps: target.fps(),
        donor_fps: donor.fps(),
        target_duration: target.duration,
        donor_duration: donor.duration,
        candidates,
        speed,
        offset,
        probes,
        stats: ResidualStats::default(),
        linear_stats: ResidualStats::default(),
        segments: vec![],
        gaps: vec![],
        fill_gain_db: 0.0,
        warnings: vec![],
        seg: opts.seg,
        measure_warnings: warnings,
    };
    segment_stage(tools, target, donor, &mut a, &env_t.data, &features[0].1, &fd, &env_dub, opts, progress)?;
    Ok(a)
}

/// Make the segments again from an analysis' probes with other segment settings (`opts.seg`):
/// no new probes; the envelopes come from the cache (decoded again without one).
pub fn resegment(
    tools: &Tools,
    target: &MediaInfo,
    donor: &MediaInfo,
    a: &Analysis,
    opts: &AnalyzeOptions,
    progress: &dyn Progress,
) -> Result<Analysis> {
    let cache = opts.cache_dir.as_deref();
    let ta = target.audio.get(a.target.track).ok_or_else(|| anyhow::anyhow!("target track out of range"))?;
    let da = donor.audio.get(a.donor.track).ok_or_else(|| anyhow::anyhow!("donor track out of range"))?;
    let env_t = decode::envelope(tools, &target.path, ta, target.duration, cache, progress)?;
    let env_d = decode::envelope(tools, &donor.path, da, donor.duration, cache, progress)?;
    let env_dub = if a.dub.track == a.donor.track {
        env_d.clone()
    } else {
        let ua = donor.audio.get(a.dub.track).ok_or_else(|| anyhow::anyhow!("dub track out of range"))?;
        decode::envelope(tools, &donor.path, ua, donor.duration, cache, progress)?
    };
    let ft = detrend(&env_t.data, 250);
    let fd = warp(&detrend(&env_d.data, 250), a.speed.factor);
    let mut out = a.clone();
    out.seg = opts.seg;
    segment_stage(tools, target, donor, &mut out, &env_t.data, &ft, &fd, &env_dub, opts, progress)?;
    Ok(out)
}

/// From the probes on: segments, gaps (placed by sound, then by picture), quiet splice points,
/// lead and tail, levels, statistics and warnings. `t_env` is the target's raw envelope, `ft`/`fd`
/// the detrended mix features (donor warped by the speed).
#[allow(clippy::too_many_arguments)]
fn segment_stage(
    tools: &Tools,
    target: &MediaInfo,
    donor: &MediaInfo,
    a: &mut Analysis,
    t_env: &[f32],
    ft: &[f32],
    fd: &[f32],
    env_dub: &Envelope,
    opts: &AnalyzeOptions,
    progress: &dyn Progress,
) -> Result<()> {
    progress.stage("locating edit steps");
    let (speed, offset) = (a.speed, a.offset);
    let span = target.duration.max(t_env.len() as f64 / ENV_RATE);
    let mut warnings = a.measure_warnings.clone();
    let (mut segments, mut gaps) = segments(&a.probes, offset, span, ft, fd, &opts.seg, opts.probe_step);
    if opts.video_gaps && target.video.is_some() && donor.video.is_some() {
        refine_gaps_by_video(tools, target, donor, speed.factor, &mut segments, &mut gaps, progress)?;
    }
    let dub_warped = warp(&env_dub.data, speed.factor);
    if segments.len() > 1 {
        snap_to_quiet(&mut segments, &dub_warped);
    }
    // Lead and tail: target time before the donor's first / after its last sample.
    if let Some(first) = segments.first() {
        if first.offset > GAP_MIN {
            gaps.insert(
                0,
                Gap {
                    start: 0.0,
                    end: first.offset,
                    kind: GapKind::Lead,
                    uncertainty: 0.0,
                    by_video: false,
                    gain_db: None,
                },
            );
        }
    }
    if let Some(last) = segments.last() {
        let end = last.target_of(env_dub.duration() / speed.factor);
        if span - end > GAP_MIN {
            gaps.push(Gap {
                start: end,
                end: span,
                kind: GapKind::Tail,
                uncertainty: 0.0,
                by_video: false,
                gain_db: None,
            });
        }
    }
    let probes = &mut a.probes;
    let fill_gain_db = level_difference(t_env, &dub_warped, probes, &segments);
    // Each gap is matched to the dub around it (scene loudness changes over a film).
    for g in gaps.iter_mut() {
        let near: Vec<Probe> = probes
            .iter()
            .filter(|p| p.target_time > g.start - 120.0 && p.target_time < g.end + 120.0)
            .cloned()
            .collect();
        if near.iter().filter(|p| p.confident).count() >= 3 {
            g.gain_db = Some(level_difference(t_env, &dub_warped, &near, &segments));
        }
    }
    for g in gaps.iter().filter(|g| g.uncertainty > 2.0) {
        warnings.push(format!(
            "a cut scene near {:.0} s could only be placed to ±{:.0} s (little shared sound there): \
             the original audio fills {:.0} s there; check it by ear",
            g.start + g.uncertainty,
            g.uncertainty,
            g.end - g.start
        ));
    }
    for p in probes.iter_mut() {
        p.segment_residual = p.target_time - (p.donor_time / speed.factor + segment_offset(&segments, p.target_time));
        p.inlier = p.confident && p.segment_residual.abs() <= opts.tolerance;
    }
    a.linear_stats = residual_stats(probes, opts.tolerance, |p| p.residual);
    a.stats = residual_stats(probes, opts.tolerance, |p| p.segment_residual);
    if segments.len() > 1 {
        warnings.push(format!(
            "offset changes {} time(s) along the film (edit differences); a single offset would \
             leave parts off by up to {:.0} ms",
            segments.len() - 1,
            segments.iter().map(|s| (s.offset - offset).abs()).fold(0.0, f64::max) * 1000.0
        ));
    }
    if let Some(s) = segments.iter().filter(|s| s.drift != 0.0).max_by(|x, y| x.drift.abs().total_cmp(&y.drift.abs())) {
        warnings.push(format!(
            "the dub drifts against the picture in {} segment(s) (up to {:.0} ms per 10 minutes); \
             it is followed smoothly",
            segments.iter().filter(|s| s.drift != 0.0).count(),
            s.drift.abs() * 600.0 * 1000.0
        ));
    }
    a.segments = segments;
    a.gaps = gaps;
    a.fill_gain_db = fill_gain_db;
    a.warnings = warnings;
    Ok(())
}

/// Place uncertain cut scenes frame-accurately by the picture; keep the audio placement when the
/// pictures do not give a clear answer.
fn refine_gaps_by_video(
    tools: &Tools,
    target: &MediaInfo,
    donor: &MediaInfo,
    speed: f64,
    segments: &mut [Segment],
    gaps: &mut [Gap],
    progress: &dyn Progress,
) -> Result<()> {
    for g in gaps.iter_mut().filter(|g| g.kind == GapKind::Cut && g.uncertainty > 0.05) {
        let Some(j) = segments.windows(2).position(|w| w[0].end == g.start && w[1].start == g.end) else { continue };
        let (off1, off2) = (segments[j].at(g.start), segments[j + 1].offset);
        progress.stage(&format!("placing the cut scene near {} by the picture", crate::report::hms(g.start)));
        let Some(p) = crate::video::place_cut(tools, target, donor, speed, off1, off2, g.start, g.end, progress)?
        else {
            continue;
        };
        if !crate::video::convincing(&p) {
            progress.info(&format!(
                "the pictures show no cut there (best {}: distance before {:.2}, after {:.2}); \
                 keeping the audio placement",
                crate::report::hms(p.start),
                p.before,
                p.after
            ));
            continue;
        }
        let len = off2 - off1;
        progress.info(&format!(
            "cut scene {} - {} placed by the picture (distance before {:.2}, after {:.2})",
            crate::report::hms(p.start),
            crate::report::hms(p.start + len),
            p.before,
            p.after
        ));
        g.start = p.start;
        g.end = p.start + len;
        g.uncertainty = 1.0 / target.fps().map(|f| f.to_f64()).unwrap_or(24.0);
        g.by_video = true;
        segments[j].end = g.start;
        segments[j + 1].set_start(g.end);
        segments[j + 1].located = g.end;
    }
    Ok(())
}

fn coarse_search(
    env_t: &Envelope,
    env_d: &Envelope,
    cands: &[(Rational, String, bool)],
    opts: &AnalyzeOptions,
) -> Vec<Candidate> {
    let ct = detrend(&decimate(&env_t.data, COARSE_DECIM), 50);
    let cd = detrend(&decimate(&env_d.data, COARSE_DECIM), 50);
    let win = (opts.coarse_window * COARSE_RATE) as usize;
    let searcher = Searcher::new(&ct, win);
    cands
        .par_iter()
        .map(|(speed, label, from_fps)| {
            let wd = warp(&cd, speed.to_f64());
            let k = opts.coarse_windows.max(2);
            let usable = wd.len().saturating_sub(win);
            let points: Vec<(f64, f64)> = (0..k)
                .filter_map(|i| {
                    let u0 = (usable as f64 * (0.02 + 0.96 * i as f64 / (k - 1) as f64)) as usize;
                    let m = searcher.find(&wd[u0..u0 + win], (2.0 * COARSE_RATE) as usize)?;
                    (m.r >= 0.15 && m.ratio() >= 1.1).then(|| ((m.lag - u0 as f64) / COARSE_RATE, m.r))
                })
                .collect();
            // Best cluster of offsets (tolerant enough for small edit steps).
            let tol = 0.15;
            let mut best = (0.0, 0usize, f64::NAN);
            for &(b, _) in &points {
                let members: Vec<(f64, f64)> = points.iter().copied().filter(|(o, _)| (o - b).abs() <= tol).collect();
                let score: f64 = members.iter().map(|m| m.1).sum();
                if score > best.0 {
                    best = (score, members.len(), fit::weighted_median(&members));
                }
            }
            Candidate {
                speed: *speed,
                label: label.clone(),
                from_fps: *from_fps,
                agreeing: best.1,
                windows: k,
                score: best.0 + if *from_fps { 1e-3 } else { 0.0 },
                offset: best.2,
            }
        })
        .collect()
}

/// Fine probes every `probe_step` of the donor, searched around the coarse line `b0`. Each window
/// is measured on the first feature (the mix); one it cannot place near the line is tried on the
/// next (the side, stricter thresholds), then in the wide search on the mix.
pub(crate) fn fine_probes(
    features: &[(Feature, Vec<f32>, Vec<f32>)],
    speed: f64,
    b0: f64,
    o: &AnalyzeOptions,
    progress: &dyn Progress,
) -> Vec<Probe> {
    let Some((_, _, fd0)) = features.first() else { return vec![] };
    let win = (o.probe_window * ENV_RATE) as usize;
    let step = (o.probe_step * ENV_RATE) as usize;
    let margin = (o.search_margin * ENV_RATE) as isize;
    let wide = (o.wide_margin * ENV_RATE) as isize;
    let shift = (b0 * ENV_RATE).round() as isize;
    let starts: Vec<usize> = (0..fd0.len().saturating_sub(win)).step_by(step.max(1)).collect();
    let done = std::sync::atomic::AtomicUsize::new(0);
    starts
        .par_iter()
        .filter_map(|&u| {
            let n = done.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            if n % 32 == 0 {
                progress.fraction(n as f64 / starts.len() as f64);
            }
            let expected = u as isize + shift;
            // Search within ±margin of the expected position; `None` if out of range.
            let search = |ft: &[f32], fd: &[f32], margin: isize| -> Option<(f64, xcorr::Match, bool)> {
                let template = fd.get(u..u + win)?;
                let lo = (expected - margin).max(0) as usize;
                let hi = ((expected + win as isize + margin).max(0) as usize).min(ft.len());
                if hi <= lo || hi - lo < win + 20 {
                    return None;
                }
                let m = xcorr::find(template, &ft[lo..hi], 100)?;
                let edge = m.lag < 1.0 || m.lag > (hi - lo - win) as f64 - 1.0;
                Some((lo as f64 + m.lag, m, edge))
            };
            let good = |(_, m, edge): &(f64, xcorr::Match, bool), f: Feature| {
                let (r, ratio) = match f {
                    Feature::Mix => (o.min_r, o.min_ratio),
                    Feature::Side => (SIDE_MIN_R, SIDE_MIN_RATIO),
                };
                !edge && m.r >= r && m.ratio() >= ratio
            };
            let wide_good =
                |(_, m, edge): &(f64, xcorr::Match, bool)| !edge && m.r >= WIDE_MIN_R && m.ratio() >= WIDE_MIN_RATIO;
            // Near the line on every feature first; a window not placeable there may lie in a scene
            // cut or added, so the wide search follows, with stricter thresholds since it has far
            // more chances to find noise.
            let mut fallback = None;
            let mut found = None;
            for (feature, ft, fd) in features {
                let near = search(ft, fd, margin);
                if let Some(n) = near.filter(|n| good(n, *feature)) {
                    found = Some((n, *feature));
                    break;
                }
                fallback = fallback.or(near.map(|n| (n, *feature)));
            }
            // The wide search stays on the mix: the side's weaker matches find noise there.
            if found.is_none() && wide > margin {
                for (feature, ft, fd) in &features[..1] {
                    let w = search(ft, fd, wide);
                    if let Some(w) = w.filter(wide_good) {
                        found = Some((w, *feature));
                        break;
                    }
                    fallback = fallback.or(w.map(|w| (w, *feature)));
                }
            }
            let confident = found.is_some();
            let ((t_start, m, _), feature) = found.or(fallback)?;
            let target_time = (t_start + win as f64 / 2.0) / ENV_RATE;
            let donor_time = (u as f64 + win as f64 / 2.0) / ENV_RATE * speed;
            let probe = Probe {
                donor_time,
                target_time,
                offset: target_time - donor_time,
                residual: (t_start - expected as f64) / ENV_RATE,
                segment_residual: 0.0,
                r: m.r,
                ratio: m.ratio(),
                confident,
                inlier: false,
                feature,
            };
            progress.event(crate::Event::Probe(probe.clone()));
            Some(probe)
        })
        .collect()
}

pub fn residual_stats(probes: &[Probe], tol: f64, res: impl Fn(&Probe) -> f64) -> ResidualStats {
    let abs: Vec<f64> = probes.iter().filter(|p| p.confident).map(|p| res(p).abs() * 1000.0).collect();
    ResidualStats {
        probes: probes.len(),
        confident: abs.len(),
        inliers: abs.iter().filter(|a| **a <= tol * 1000.0).count(),
        median_abs_ms: fit::median(&abs),
        p95_abs_ms: fit::percentile(&abs, 0.95),
        max_abs_ms: abs.iter().copied().fold(0.0, f64::max),
        within_tolerance: if abs.is_empty() {
            0.0
        } else {
            abs.iter().filter(|a| **a <= tol * 1000.0).count() as f64 / abs.len() as f64
        },
    }
}

/// Offset at target time `t` (the segment containing it, its drift included).
pub fn segment_offset(segs: &[Segment], t: f64) -> f64 {
    segs.iter().rev().find(|s| s.start <= t).or(segs.first()).map(|s| s.at(t)).unwrap_or(0.0)
}

/// Forward jumps longer than this become gaps filled from the original audio; shorter ones are
/// spliced like any step.
pub const GAP_MIN: f64 = 0.5;
/// Half a fine probe window: how far an edit may lie outside the probes that measured it.
const PROBE_HALF: f64 = 7.5;
/// Acceptance for wide-search matches.
const WIDE_MIN_R: f64 = 0.35;
/// Thresholds for a probe on the side envelope. Its matches are weaker evidence than the mix's
/// (on Southpaw and The Wild Robot most side matches below r 0.4 were wrong; on LOTR, 90 % above
/// it agreed with their neighbours).
const SIDE_MIN_R: f64 = 0.4;
const SIDE_MIN_RATIO: f64 = 1.3;
const WIDE_MIN_RATIO: f64 = 1.5;

/// Window (seconds) used to place a step between its neighbouring probes.
const BOUNDARY_WINDOW: f64 = 4.0;
const BOUNDARY_STEP: f64 = 0.25;
/// A probe counts for the segmentation only when `SUPPORT_NEED` others within `SUPPORT_WINDOW`
/// seconds agree with it within `SUPPORT_AGREE` (plus the largest drift over their distance): two
/// stray probes minutes apart must not make a segment (LOTR made 15 such levels).
const SUPPORT_WINDOW: f64 = 60.0;
const SUPPORT_AGREE: f64 = 0.015;
const SUPPORT_NEED: usize = 2;
/// Differences below this scale (seconds) cost little: a few milliseconds do not matter for sync,
/// and the probes' own noise (often 0.5 ms) would otherwise turn every wobble into a segment.
const NOISE_FLOOR: f64 = 0.004;
/// Largest drift a segment may have (seconds per second) and the shortest segment that may drift.
const MAX_DRIFT: f64 = 5e-4;
const MIN_DRIFT_LENGTH: f64 = 300.0;
/// A drift must move the offset at least this much (seconds) over its segment (Southpaw's first
/// segment fits -3 ppm, 10 ms over 49 minutes: not worth following).
const MIN_DRIFT_CHANGE: f64 = 0.015;
/// Fewest probes a drifting segment needs: The Two Towers' credits made a +350 ppm drift from 4
/// probes around a +180 ms step.
const MIN_DRIFT_PROBES: usize = 12;
/// Smallest step kept between segments (seconds): a smaller one only adds a splice (the old
/// level rule used 15 ms; Southpaw's smallest real step is 24 ms).
const MIN_STEP: f64 = 0.012;
/// Extra cost of a drifting segment, relative to the cost of a segment.
const DRIFT_PENALTY: f64 = 1.0;

/// Weight of a probe in the segmentation: its evidence (correlation), 0.01 ... 1.
fn probe_weight(p: &Probe) -> f64 {
    ((p.r - 0.15) / 0.35).clamp(0.1, 1.0).powi(2)
}

/// Split the confident, supported probes into segments (an offset line each) by penalised optimal
/// partitioning, prune levels the sound contradicts, then place each boundary where short-window
/// correlation switches from favouring the previous line to favouring the next. A jump forward by
/// more than `GAP_MIN` means the target has content the donor lacks: that stretch becomes a gap and
/// the next segment starts after it.
fn segments(
    probes: &[Probe],
    offset: f64,
    span: f64,
    ft: &[f32],
    fd: &[f32],
    so: &SegmentOptions,
    step: f64,
) -> (Vec<Segment>, Vec<Gap>) {
    let mut obs: Vec<Obs> = probes
        .iter()
        .filter(|p| p.confident)
        .map(|p| Obs { t: p.target_time, y: p.residual, w: probe_weight(p) })
        .collect();
    obs.sort_by(|a, b| a.t.total_cmp(&b.t));
    let max_drift = if so.drift == DriftMode::Off { 0.0 } else { MAX_DRIFT };
    let keep = fit::supported(&obs, SUPPORT_WINDOW, SUPPORT_AGREE, SUPPORT_NEED, max_drift);
    // Too little support (a few probes in all): use every confident probe.
    let mut obs: Vec<Obs> = if keep.len() >= 3 { keep.iter().map(|&i| obs[i]).collect() } else { obs };
    // Sensitivity 0 or nothing to split: the robust single offset of the line fit, no drift.
    if obs.is_empty() || so.sensitivity <= 0.0 {
        return (
            vec![Segment {
                start: 0.0,
                end: span,
                offset,
                drift: 0.0,
                probes: obs.len(),
                first_probe: obs.first().map_or(0.0, |o| o.t),
                last_probe: obs.last().map_or(span, |o| o.t),
                located: 0.0,
            }],
            vec![],
        );
    }
    let scale = fit::noise_scale(&obs, NOISE_FLOOR);
    let pieces = loop {
        let penalty = so.penalty(obs.len());
        let params = fit::PartitionParams {
            penalty: if penalty.is_finite() { penalty } else { 1e300 },
            drift_penalty: if penalty.is_finite() { DRIFT_PENALTY * penalty } else { 10.0 * (obs.len() as f64).ln() },
            drift: so.drift,
            min_count: so.min_probes.max(1),
            min_len: so.min_length,
            step,
            max_drift: MAX_DRIFT,
            min_drift_len: MIN_DRIFT_LENGTH,
            min_drift_change: MIN_DRIFT_CHANGE,
            min_drift_count: MIN_DRIFT_PROBES,
            min_step: MIN_STEP,
        };
        let pieces = fit::partition(&obs, scale, &params);
        // A level whose own line explains its stretch worse than a neighbour's does (a few probes
        // locked onto repetitive music one period off): drop its probes and partition again.
        match false_level(&pieces, &obs, offset, ft, fd) {
            Some(k) if pieces.len() > 1 => {
                let (a, b) = (pieces[k].first, pieces[k].last);
                obs.drain(a..=b);
            }
            _ => break pieces,
        }
    };
    // Every confident probe (also those the support filter left out) narrows where a boundary
    // can be: after the last that agrees with the line before it, before the first that agrees
    // with the line after (Two Towers: two unsupported probes held the old offset 260 s longer).
    let mut all: Vec<(f64, f64)> = probes.iter().filter(|p| p.confident).map(|p| (p.target_time, p.residual)).collect();
    all.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut out: Vec<Segment> = Vec::new();
    let mut gaps = Vec::new();
    for (i, l) in pieces.iter().enumerate() {
        let (mut first, last) = (obs[l.first].t, obs[l.last].t);
        // (end of the previous segment, start of this one); they differ by a gap.
        let (prev_end, start) = if i == 0 {
            (0.0, 0.0)
        } else {
            let prev = &pieces[i - 1];
            let mut prev_last = obs[prev.last].t;
            let agrees = |y: f64, line: f64| (y - line).abs() <= SUPPORT_AGREE;
            let (lo, hi) = (prev_last, first);
            for &(t, y) in all.iter().filter(|(t, _)| *t > lo && *t < hi) {
                if agrees(y, prev.at(&obs, t)) {
                    prev_last = t;
                }
            }
            if let Some(&(t, _)) = all.iter().find(|(t, y)| *t > prev_last && *t < first && agrees(*y, l.at(&obs, *t)))
            {
                first = t;
            }
            if let Some(s) = out.last_mut() {
                s.last_probe = prev_last;
            }
            let (a, b) = (offset + prev.at(&obs, prev_last), offset + l.at(&obs, first));
            let jump = b - a;
            if jump > GAP_MIN {
                // Probe times are window centres; the edit can sit up to half a window outside.
                let half = PROBE_HALF;
                let t0 = (prev_last - half).max(0.0);
                let t1 = (first + half).min(span);
                // An uncertain gap covers its whole uncertainty: the dub only plays where its
                // offset is proven, the original audio (in sync by definition) fills the rest.
                let (cut, uncertainty) = locate_gap(ft, fd, t0, t1, a, b, jump);
                let (g0, g1) = ((cut - uncertainty).max(0.0), (cut + jump + uncertainty).min(span));
                gaps.push(Gap { start: g0, end: g1, kind: GapKind::Cut, uncertainty, by_video: false, gain_db: None });
                (g0, g1)
            } else {
                // A probe is the centre of a window: the step may lie half a window past the
                // narrowing probes (never outside the probes of the two segments).
                let t = locate_step(ft, fd, (prev_last - PROBE_HALF).max(lo), (first + PROBE_HALF).min(hi), a, b);
                (t, t)
            }
        };
        if let Some(last) = out.last_mut() {
            last.end = prev_end;
        }
        out.push(Segment {
            start,
            end: span,
            offset: offset + l.at(&obs, start),
            drift: l.slope,
            probes: l.last + 1 - l.first,
            first_probe: first,
            last_probe: last,
            located: start,
        });
    }
    (out, gaps)
}

/// The first piece whose own (mean) offset explains its probe stretch worse, by 0.05 mean
/// correlation, than a neighbour's offset does.
fn false_level(pieces: &[fit::Piece], obs: &[Obs], offset: f64, ft: &[f32], fd: &[f32]) -> Option<usize> {
    // Mean 4 s correlation over [t0, t1] with the donor at offset `o`.
    let fit_at = |t0: f64, t1: f64, o: f64| -> f64 {
        let n = ((t1 - t0) / 2.0).ceil().max(1.0) as usize;
        let v: Vec<f64> = (0..=n)
            .filter_map(|k| local_corr(ft, fd, t0 + (t1 - t0) * k as f64 / n as f64, o, BOUNDARY_WINDOW))
            .collect();
        if v.is_empty() { f64::NAN } else { v.iter().sum::<f64>() / v.len() as f64 }
    };
    let mid = |p: &fit::Piece| {
        let (t0, t1) = (obs[p.first].t, obs[p.last].t);
        offset + p.at(obs, (t0 + t1) / 2.0)
    };
    (0..pieces.len()).find(|&i| {
        let (t0, t1) = (obs[pieces[i].first].t, obs[pieces[i].last].t);
        let own = fit_at(t0, t1, mid(&pieces[i]));
        let other = [i.checked_sub(1), (i + 1 < pieces.len()).then_some(i + 1)]
            .into_iter()
            .flatten()
            .map(|j| fit_at(t0, t1, mid(&pieces[j])))
            .filter(|v| v.is_finite())
            .fold(f64::NAN, f64::max);
        own.is_finite() && other > own + 0.05
    })
}

/// Median level difference dub minus target (dB) over the confident probes, from the envelopes
/// (`dub` warped onto the target time scale), clamped to a sane range.
fn level_difference(target: &[f32], dub: &[f32], probes: &[Probe], segs: &[Segment]) -> f64 {
    let energy = |x: &[f32], c: f64| -> Option<f64> {
        let (lo, hi) = (((c - PROBE_HALF) * ENV_RATE) as isize, ((c + PROBE_HALF) * ENV_RATE) as isize);
        if lo < 0 || hi as usize > x.len() {
            return None;
        }
        Some(x[lo as usize..hi as usize].iter().map(|&v| (v as f64).exp()).sum::<f64>())
    };
    let mut d: Vec<f64> = probes
        .iter()
        .filter(|p| p.confident)
        .filter_map(|p| {
            let t = p.target_time;
            let et = energy(target, t)?;
            let ed = energy(dub, t - segment_offset(segs, t))?;
            (et > 0.0 && ed > 0.0).then(|| 10.0 * (ed / et).log10())
        })
        .collect();
    if d.is_empty() {
        return 0.0;
    }
    d.sort_by(f64::total_cmp);
    d[d.len() / 2].clamp(-20.0, 12.0)
}

/// Pearson correlation of target and warped donor features over `[t - w/2, t + w/2]` when the
/// donor is placed with offset `off` (target index = donor index + off).
fn local_corr(ft: &[f32], fd: &[f32], t: f64, off: f64, window: f64) -> Option<f64> {
    let h = (window / 2.0 * ENV_RATE) as isize;
    let i = (t * ENV_RATE) as isize;
    let o = (off * ENV_RATE).round() as isize;
    if i - h < 0 || i + h > ft.len() as isize || i - h - o < 0 || i + h - o > fd.len() as isize {
        return None;
    }
    let a = &ft[(i - h) as usize..(i + h) as usize];
    let b = &fd[(i - h - o) as usize..(i + h - o) as usize];
    let n = a.len() as f64;
    let (ma, mb) = (a.iter().map(|&x| x as f64).sum::<f64>() / n, b.iter().map(|&x| x as f64).sum::<f64>() / n);
    let (mut sab, mut saa, mut sbb) = (0.0, 0.0, 0.0);
    for (&x, &y) in a.iter().zip(b) {
        let (x, y) = (x as f64 - ma, y as f64 - mb);
        sab += x * y;
        saa += x * x;
        sbb += y * y;
    }
    (saa > 1e-9 && sbb > 1e-9).then(|| sab / (saa * sbb).sqrt())
}

/// Step in `[t0, t1]` between offsets `a` (before) and `b` (after): a coarse pass with
/// `BOUNDARY_WINDOW` windows, then a fine pass with 1 s windows at 20 ms around it.
fn locate_step(ft: &[f32], fd: &[f32], t0: f64, t1: f64, a: f64, b: f64) -> f64 {
    let coarse = split(ft, fd, t0, t1, a, b, BOUNDARY_WINDOW, BOUNDARY_STEP);
    split(ft, fd, (coarse - 1.5).max(t0), (coarse + 1.5).min(t1), a, b, 1.0, 0.02)
}

/// Split maximising "a fits before, b fits after" on a grid of `step` with windows of `window`.
#[allow(clippy::too_many_arguments)]
fn split(ft: &[f32], fd: &[f32], t0: f64, t1: f64, a: f64, b: f64, window: f64, step: f64) -> f64 {
    let n = ((t1 - t0) / step).ceil().max(1.0) as usize;
    let ts: Vec<f64> = (0..=n).map(|k| t0 + (t1 - t0) * k as f64 / n as f64).collect();
    // d > 0: offset `a` fits better at that time.
    let d: Vec<f64> = ts
        .iter()
        .map(|&t| match (local_corr(ft, fd, t, a, window), local_corr(ft, fd, t, b, window)) {
            (Some(x), Some(y)) => x - y,
            _ => 0.0,
        })
        .collect();
    let total: f64 = d.iter().sum();
    let (mut best, mut best_k, mut acc) = (f64::MIN, 0usize, 0.0);
    // score(k) = sum(d[..k]) - sum(d[k..])
    for k in 0..=d.len() {
        let score = acc - (total - acc);
        if score > best {
            best = score;
            best_k = k;
        }
        if k < d.len() {
            acc += d[k];
        }
    }
    if best_k == 0 {
        ts[0]
    } else if best_k >= ts.len() {
        ts[ts.len() - 1]
    } else {
        (ts[best_k - 1] + ts[best_k]) / 2.0
    }
}

/// Correlation a window must reach to count as evidence when placing a gap; dialogue scenes
/// hover around zero (even slightly negative) for either offset and must not steer the result.
const GAP_EVIDENCE: f64 = 0.1;

/// Start of a `gap`-second stretch of target content between offset `a` (before) and `b` (after),
/// maximising clear evidence for `a` before it and for `b` after it. Positions that explain the
/// evidence equally well form an interval; its middle is returned with half its width as the
/// uncertainty.
fn locate_gap(ft: &[f32], fd: &[f32], t0: f64, t1: f64, a: f64, b: f64, gap: f64) -> (f64, f64) {
    let (c, u) = gap_pass(ft, fd, t0, t1, a, b, gap, BOUNDARY_WINDOW, BOUNDARY_STEP);
    if u > 5.0 {
        return (c, u);
    }
    // Clear evidence: refine with 1 s windows.
    let (f0, f1) = ((c - u - 1.5).max(t0), (c + u + gap + 1.5).min(t1));
    gap_pass(ft, fd, f0, f1, a, b, gap, 1.0, 0.02)
}

#[allow(clippy::too_many_arguments)]
fn gap_pass(ft: &[f32], fd: &[f32], t0: f64, t1: f64, a: f64, b: f64, gap: f64, window: f64, step: f64) -> (f64, f64) {
    let n = ((t1 - t0) / step).ceil().max(1.0) as usize;
    let ts: Vec<f64> = (0..=n).map(|k| t0 + (t1 - t0) * k as f64 / n as f64).collect();
    let ev = |o: f64| -> Vec<f64> {
        ts.iter().map(|&t| local_corr(ft, fd, t, o, window).map_or(0.0, |c| (c - GAP_EVIDENCE).max(0.0))).collect()
    };
    let (ea, eb) = (ev(a), ev(b));
    // pa[k] = evidence for a before grid k; sb[j] = evidence for b from grid j on.
    let mut pa = vec![0.0; ts.len() + 1];
    for i in 0..ts.len() {
        pa[i + 1] = pa[i] + ea[i];
    }
    let mut sb = vec![0.0; ts.len() + 1];
    for i in (0..ts.len()).rev() {
        sb[i] = sb[i + 1] + eb[i];
    }
    let scores: Vec<(f64, f64)> = (0..ts.len())
        .take_while(|&k| ts[k] + gap <= t1)
        .map(|k| (ts[k], pa[k] + sb[ts.partition_point(|&t| t < ts[k] + gap - 1e-9)]))
        .collect();
    let Some(best) = scores.iter().map(|s| s.1).max_by(f64::total_cmp) else {
        return ((t0 + t1 - gap) / 2.0, (t1 - t0 - gap).max(0.0) / 2.0);
    };
    let tie: Vec<f64> = scores.iter().filter(|s| s.1 >= best * 0.97 - 1e-9).map(|s| s.0).collect();
    let (lo, hi) = (tie[0], tie[tie.len() - 1]);
    ((lo + hi) / 2.0, (hi - lo) / 2.0)
}

/// How far (seconds) a step may move to reach a quiet point, and the quiet window length.
const SNAP_RANGE: f64 = 0.5;
const SNAP_WINDOW: f64 = 0.3;

/// Move each step to the quietest `SNAP_WINDOW` of the dub within `SNAP_RANGE` (bounded by the
/// probes that measured either offset), so a splice lands in a pause rather than mid-word.
/// `dub` is the dub's log-energy envelope warped onto the target time scale.
fn snap_to_quiet(segs: &mut [Segment], dub: &[f32]) {
    let half = (SNAP_WINDOW / 2.0 * ENV_RATE) as isize;
    // Linear energy summed over the window around target time t, dub placed with offset `off`.
    let energy = |t: f64, off: f64| -> Option<f64> {
        let c = ((t - off) * ENV_RATE) as isize;
        if c - half < 0 || c + half >= dub.len() as isize {
            return None;
        }
        Some(dub[(c - half) as usize..(c + half) as usize].iter().map(|&x| (x as f64).exp()).sum())
    };
    for i in 1..segs.len() {
        let (a, b) = (segs[i - 1].at(segs[i].start), segs[i].offset);
        if b - a > GAP_MIN {
            continue; // a gap boundary: content edges, filled from the original
        }
        let lo = (segs[i].start - SNAP_RANGE).max(segs[i - 1].last_probe);
        let hi = (segs[i].start + SNAP_RANGE).min(segs[i].first_probe);
        let mut best: Option<(f64, f64)> = None;
        let mut t = lo;
        while t <= hi {
            // Both sides of the splice should be quiet.
            if let (Some(x), Some(y)) = (energy(t, a), energy(t, b)) {
                let e = x.max(y);
                if best.is_none_or(|(_, be)| e < be) {
                    best = Some((t, e));
                }
            }
            t += 0.01;
        }
        if let Some((t, _)) = best {
            segs[i].set_start(t);
            segs[i - 1].end = t;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn noise(n: usize) -> Vec<f32> {
        let mut s = 12345u64;
        (0..n)
            .map(|_| {
                s = s.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                ((s >> 33) as f32 / (1u64 << 31) as f32) - 0.5
            })
            .collect()
    }

    #[test]
    fn locates_a_cut_scene_as_a_gap() {
        // The donor lacks target seconds 40..45: offset 0 before, +5 after, a 5 s gap at 40.
        let ft = noise(100_000);
        let fd: Vec<f32> = ft[..40_000].iter().chain(&ft[45_000..]).copied().collect();
        let (cut, unc) = locate_gap(&ft, &fd, 30.0, 60.0, 0.0, 5.0, 5.0);
        assert!(unc < 0.6, "uncertainty {unc}");
        assert!((cut - 40.0).abs() < 0.2, "cut at {cut}");
    }

    #[test]
    fn locates_an_inserted_scene_as_a_step() {
        // The donor has 3 s extra at target second 50: offset 0 before, -3 after.
        let ft = noise(100_000);
        let extra = noise(3_000).iter().map(|x| x * 0.7).collect::<Vec<_>>();
        let fd: Vec<f32> = ft[..50_000].iter().chain(&extra).chain(&ft[50_000..]).copied().collect();
        let step = locate_step(&ft, &fd, 40.0, 60.0, 0.0, -3.0);
        assert!((step - 50.0).abs() < 0.1, "step at {step}");
    }

    #[test]
    fn side_feature_places_windows_the_mix_cannot() {
        // The mix envelopes are unrelated (different dialogue); the sides share the music, shifted
        // by 0.5 s (donor time + 0.5 = target time). Every probe must come from the side, on the line.
        let n = 200_000;
        let st = noise(n);
        let sd: Vec<f32> = st[500..].to_vec();
        let mt = noise(n + 7);
        let md: Vec<f32> = mt.iter().rev().take(n - 500).copied().collect();
        let features = vec![(Feature::Mix, mt[..n].to_vec(), md), (Feature::Side, st, sd)];
        let o = AnalyzeOptions { wide_margin: 0.0, ..AnalyzeOptions::default() };
        let probes = fine_probes(&features, 1.0, 0.5, &o, &crate::progress::Silent);
        assert!(!probes.is_empty());
        assert!(probes.iter().all(|p| p.confident && p.feature == Feature::Side), "{probes:?}");
        assert!(probes.iter().all(|p| p.residual.abs() < 0.002));
        // Without the side, nothing is confident.
        let probes = fine_probes(&features[..1], 1.0, 0.5, &o, &crate::progress::Silent);
        assert!(probes.iter().all(|p| !p.confident));
    }
}
