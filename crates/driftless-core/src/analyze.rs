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
use crate::fit::{self, Pt};
use crate::plan::{Speed, known_speeds};
use crate::probe::{AudioStream, MediaInfo};
use crate::xcorr::{self, Searcher};
use crate::{Progress, Rational, Tools};
use anyhow::{Result, bail};
use rayon::prelude::*;
use serde::Serialize;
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
            coarse_windows: 24,
            coarse_window: 60.0,
            force_speed: None,
            min_r: 0.25,
            min_ratio: 1.15,
            tolerance: 0.03,
            cache_dir: decode::default_cache_dir(),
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

/// A run of probes with a common offset, on the target timeline.
#[derive(Clone, Debug, Serialize)]
pub struct Segment {
    pub start: f64,
    pub end: f64,
    /// Offset (seconds) relative to the stretched donor: `target = donor / speed + offset`.
    pub offset: f64,
    pub probes: usize,
    /// Target times of the first and last probe measured at this offset.
    pub first_probe: f64,
    pub last_probe: f64,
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
    pub warnings: Vec<String>,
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
    let t_track = pick_target_track(target, opts.target_track)?;
    let dub = pick_dub_track(target, donor, opts.dub_track)?;
    let d_track = match opts.ref_track {
        Some(i) => pick_dub_track(target, donor, Some(i))?,
        None => pick_donor_ref(&target.audio[t_track], donor, dub),
    };
    let cache = opts.cache_dir.as_deref();

    progress.stage("decoding target audio");
    let env_t = decode::envelope(tools, &target.path, t_track, target.duration, cache, progress)?;
    progress.stage("decoding donor audio");
    let env_d = decode::envelope(tools, &donor.path, d_track, donor.duration, cache, progress)?;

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
    let ft = detrend(&env_t.data, 250);
    let fd = warp(&detrend(&env_d.data, 250), s);
    let mut probes = fine_probes(&ft, &fd, s, best.offset, opts, progress);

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
    progress.stage("locating edit steps");
    let fd = if use_slope { warp(&detrend(&env_d.data, 250), speed.factor) } else { fd };
    let mut segments = segments(&probes, offset, span, &ft, &fd);
    if segments.len() > 1 {
        let env_dub = if dub == d_track {
            env_d.clone()
        } else {
            progress.stage("decoding dub track");
            decode::envelope(tools, &donor.path, dub, donor.duration, cache, progress)?
        };
        snap_to_quiet(&mut segments, &warp(&env_dub.data, speed.factor));
    }
    for p in probes.iter_mut() {
        p.segment_residual = p.target_time - (p.donor_time / speed.factor + segment_offset(&segments, p.target_time));
        p.inlier = p.confident && p.segment_residual.abs() <= opts.tolerance;
    }
    let linear_stats = residual_stats(&probes, opts.tolerance, |p| p.residual);
    let stats = residual_stats(&probes, opts.tolerance, |p| p.segment_residual);
    if segments.len() > 1 {
        warnings.push(format!(
            "offset changes {} time(s) along the film (edit differences); a single offset would \
             leave parts off by up to {:.0} ms",
            segments.len() - 1,
            segments.iter().map(|s| (s.offset - offset).abs()).fold(0.0, f64::max) * 1000.0
        ));
    }

    Ok(Analysis {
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
        stats,
        linear_stats,
        segments,
        warnings,
    })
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

pub(crate) fn fine_probes(
    ft: &[f32],
    fd: &[f32],
    speed: f64,
    b0: f64,
    o: &AnalyzeOptions,
    progress: &dyn Progress,
) -> Vec<Probe> {
    let win = (o.probe_window * ENV_RATE) as usize;
    let step = (o.probe_step * ENV_RATE) as usize;
    let margin = (o.search_margin * ENV_RATE) as isize;
    let shift = (b0 * ENV_RATE).round() as isize;
    let starts: Vec<usize> = (0..fd.len().saturating_sub(win)).step_by(step.max(1)).collect();
    let done = std::sync::atomic::AtomicUsize::new(0);
    starts
        .par_iter()
        .filter_map(|&u| {
            let n = done.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            if n % 32 == 0 {
                progress.fraction(n as f64 / starts.len() as f64);
            }
            let expected = u as isize + shift;
            let lo = (expected - margin).max(0) as usize;
            let hi = ((expected + win as isize + margin).max(0) as usize).min(ft.len());
            if hi <= lo || hi - lo < win + 20 {
                return None;
            }
            let m = xcorr::find(&fd[u..u + win], &ft[lo..hi], 100)?;
            let edge = m.lag < 1.0 || m.lag > (hi - lo - win) as f64 - 1.0;
            let t_start = lo as f64 + m.lag;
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
                confident: !edge && m.r >= o.min_r && m.ratio() >= o.min_ratio,
                inlier: false,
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

/// Offset of the segment containing target time `t`.
pub fn segment_offset(segs: &[Segment], t: f64) -> f64 {
    segs.iter().rev().find(|s| s.start <= t).or(segs.first()).map(|s| s.offset).unwrap_or(0.0)
}

/// Smallest offset change treated as an edit step, and how closely the probes of a new level must
/// agree with each other.
const STEP_MIN: f64 = 0.015;
const STEP_AGREE: f64 = 0.008;
/// Window (seconds) used to place a step between its neighbouring probes.
const BOUNDARY_WINDOW: f64 = 4.0;
const BOUNDARY_STEP: f64 = 0.25;

/// Group confident probes into constant-offset runs, then place each boundary where short-window
/// correlation switches from favouring the previous offset to favouring the next.
fn segments(probes: &[Probe], offset: f64, span: f64, ft: &[f32], fd: &[f32]) -> Vec<Segment> {
    let mut pts: Vec<(f64, f64)> = probes.iter().filter(|p| p.confident).map(|p| (p.target_time, p.residual)).collect();
    pts.sort_by(|a, b| a.0.total_cmp(&b.0));
    let lv = fit::levels(&pts, STEP_MIN, STEP_AGREE, 2);
    let mut out: Vec<Segment> = Vec::new();
    for (i, l) in lv.iter().enumerate() {
        let start = if i == 0 {
            0.0
        } else {
            let prev = &lv[i - 1];
            locate_step(ft, fd, prev.last, l.first, offset + prev.level, offset + l.level)
        };
        if let Some(last) = out.last_mut() {
            last.end = start;
        }
        out.push(Segment {
            start,
            end: span,
            offset: offset + l.level,
            probes: l.count,
            first_probe: l.first,
            last_probe: l.last,
        });
    }
    out
}

/// Pearson correlation of target and warped donor features over `[t - w/2, t + w/2]` when the
/// donor is placed with offset `off` (target index = donor index + off).
fn local_corr(ft: &[f32], fd: &[f32], t: f64, off: f64) -> Option<f64> {
    let h = (BOUNDARY_WINDOW / 2.0 * ENV_RATE) as isize;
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

/// Best split point in `[t0, t1]` between offsets `a` (before) and `b` (after).
fn locate_step(ft: &[f32], fd: &[f32], t0: f64, t1: f64, a: f64, b: f64) -> f64 {
    let n = ((t1 - t0) / BOUNDARY_STEP).ceil().max(1.0) as usize;
    let ts: Vec<f64> = (0..=n).map(|k| t0 + (t1 - t0) * k as f64 / n as f64).collect();
    // d > 0: offset `a` fits better at that time.
    let d: Vec<f64> = ts
        .iter()
        .map(|&t| match (local_corr(ft, fd, t, a), local_corr(ft, fd, t, b)) {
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

/// How far (seconds) a step may move to reach a quiet point, and the quiet window length.
const SNAP_RANGE: f64 = 3.0;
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
        let (a, b) = (segs[i - 1].offset, segs[i].offset);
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
            segs[i].start = t;
            segs[i - 1].end = t;
        }
    }
}
