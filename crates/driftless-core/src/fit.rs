//! Robust statistics: medians, percentiles, RANSAC lines and level-shift segmentation.

use serde::Serialize;

pub fn median(v: &[f64]) -> f64 {
    percentile(v, 0.5)
}

/// Linear-interpolated percentile, `p` in 0..=1. NaN for empty input.
pub fn percentile(v: &[f64], p: f64) -> f64 {
    if v.is_empty() {
        return f64::NAN;
    }
    let mut s = v.to_vec();
    s.sort_by(f64::total_cmp);
    let pos = p.clamp(0.0, 1.0) * (s.len() - 1) as f64;
    let i = pos.floor() as usize;
    let f = pos - i as f64;
    if i + 1 < s.len() { s[i] * (1.0 - f) + s[i + 1] * f } else { s[i] }
}

/// Weighted median of `(value, weight)` pairs.
pub fn weighted_median(v: &[(f64, f64)]) -> f64 {
    let mut s = v.to_vec();
    s.sort_by(|a, b| a.0.total_cmp(&b.0));
    let total: f64 = s.iter().map(|x| x.1).sum();
    let mut acc = 0.0;
    for (x, w) in &s {
        acc += w;
        if acc >= total / 2.0 {
            return *x;
        }
    }
    s.last().map(|x| x.0).unwrap_or(f64::NAN)
}

/// A weighted 2D point.
#[derive(Clone, Copy, Debug)]
pub struct Pt {
    pub x: f64,
    pub y: f64,
    pub w: f64,
}

#[derive(Clone, Copy, Debug, Serialize)]
pub struct Line {
    pub slope: f64,
    pub intercept: f64,
}

impl Line {
    pub fn at(&self, x: f64) -> f64 {
        self.slope * x + self.intercept
    }
}

/// RANSAC line fit: every point pair (or every point, for `slope = false`) is a hypothesis; the
/// one with the largest inlier weight within `tol` wins and is refit on its inliers (weighted least
/// squares, or weighted median for a constant). Deterministic. Returns the line, inlier mask and
/// inlier weight.
pub fn ransac(pts: &[Pt], tol: f64, slope: bool) -> Option<(Line, Vec<bool>, f64)> {
    if pts.is_empty() {
        return None;
    }
    let score = |l: &Line| -> f64 { pts.iter().filter(|p| (p.y - l.at(p.x)).abs() <= tol).map(|p| p.w).sum() };
    let mut best = (Line { slope: 0.0, intercept: pts[0].y }, f64::MIN);
    if slope && pts.len() >= 2 {
        // Bounded hypothesis count: stride through pairs when there are many points.
        let n = pts.len();
        let stride = (n * n / 2 / 40_000).max(1);
        let mut c = 0usize;
        for i in 0..n {
            for j in i + 1..n {
                c += 1;
                if c % stride != 0 || (pts[j].x - pts[i].x).abs() < 1e-9 {
                    continue;
                }
                let s = (pts[j].y - pts[i].y) / (pts[j].x - pts[i].x);
                let l = Line { slope: s, intercept: pts[i].y - s * pts[i].x };
                let sc = score(&l);
                if sc > best.1 {
                    best = (l, sc);
                }
            }
        }
    } else {
        for p in pts {
            let l = Line { slope: 0.0, intercept: p.y };
            let sc = score(&l);
            if sc > best.1 {
                best = (l, sc);
            }
        }
    }
    let mut line = best.0;
    // Two refinement rounds on the inlier set.
    for _ in 0..2 {
        let inl: Vec<&Pt> = pts.iter().filter(|p| (p.y - line.at(p.x)).abs() <= tol).collect();
        if inl.is_empty() {
            break;
        }
        line = if slope && inl.len() >= 2 {
            wls(&inl).unwrap_or(line)
        } else {
            Line { slope: 0.0, intercept: weighted_median(&inl.iter().map(|p| (p.y, p.w)).collect::<Vec<_>>()) }
        };
    }
    let mask: Vec<bool> = pts.iter().map(|p| (p.y - line.at(p.x)).abs() <= tol).collect();
    let w = pts.iter().zip(&mask).filter(|(_, m)| **m).map(|(p, _)| p.w).sum();
    Some((line, mask, w))
}

fn wls(p: &[&Pt]) -> Option<Line> {
    let sw: f64 = p.iter().map(|q| q.w).sum();
    let mx = p.iter().map(|q| q.w * q.x).sum::<f64>() / sw;
    let my = p.iter().map(|q| q.w * q.y).sum::<f64>() / sw;
    let sxx: f64 = p.iter().map(|q| q.w * (q.x - mx).powi(2)).sum();
    let sxy: f64 = p.iter().map(|q| q.w * (q.x - mx) * (q.y - my)).sum();
    if sxx < 1e-12 {
        return None;
    }
    let slope = sxy / sxx;
    Some(Line { slope, intercept: my - slope * mx })
}

/// A run of probes sharing one offset level.
#[derive(Clone, Debug, Serialize)]
pub struct Level {
    /// Time of the first and last member probe.
    pub first: f64,
    pub last: f64,
    pub level: f64,
    pub count: usize,
}

/// Split a time-ordered residual series into constant levels. A new level starts when at least
/// `min_run` consecutive points agree with each other (within `agree`) and all sit more than
/// `step` away from the current level; isolated deviating points are treated as outliers.
pub fn levels(pts: &[(f64, f64)], step: f64, agree: f64, min_run: usize) -> Vec<Level> {
    let mut out: Vec<Level> = Vec::new();
    let mut cur: Vec<(f64, f64)> = Vec::new();
    let mut i = 0;
    // Level of a run: median of its most recent points, so slow creep is followed.
    let lvl = |c: &[(f64, f64)]| median(&c[c.len().saturating_sub(15)..].iter().map(|p| p.1).collect::<Vec<_>>());
    while i < pts.len() {
        if cur.is_empty() {
            cur.push(pts[i]);
            i += 1;
            continue;
        }
        let level = lvl(&cur);
        if (pts[i].1 - level).abs() <= step {
            cur.push(pts[i]);
            i += 1;
            continue;
        }
        let run: Vec<(f64, f64)> = pts[i..].iter().take(min_run).copied().collect();
        let run_level = median(&run.iter().map(|p| p.1).collect::<Vec<_>>());
        let is_shift =
            run.len() == min_run && run.iter().all(|p| (p.1 - level).abs() > step && (p.1 - run_level).abs() <= agree);
        if is_shift {
            out.push(finish(&cur));
            cur = run;
            i += min_run;
        } else {
            i += 1; // outlier
        }
    }
    if !cur.is_empty() {
        out.push(finish(&cur));
    }
    // A single-point first level is noise; merge it forward.
    if out.len() > 1 && out[0].count < 2 {
        let first = out.remove(0);
        out[0].first = first.first;
    }
    out
}

fn finish(c: &[(f64, f64)]) -> Level {
    Level {
        first: c[0].0,
        last: c[c.len() - 1].0,
        level: median(&c.iter().map(|p| p.1).collect::<Vec<_>>()),
        count: c.len(),
    }
}

/// A probe for [`partition`]: target time, residual (seconds) and weight (evidence).
#[derive(Clone, Copy, Debug)]
pub struct Obs {
    pub t: f64,
    pub y: f64,
    pub w: f64,
}

/// How [`partition`] may model drift inside a piece.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DriftMode {
    /// A piece gets a slope when it explains the probes clearly better (costs a penalty).
    #[default]
    Auto,
    /// Constant offsets only.
    Off,
    /// Every piece fits a slope (no penalty).
    On,
}

/// Settings of [`partition`].
#[derive(Clone, Copy, Debug)]
pub struct PartitionParams {
    /// Cost of one more piece, in units of squared noise (larger: fewer pieces).
    pub penalty: f64,
    /// Extra cost of a slope in a piece (`DriftMode::Auto`).
    pub drift_penalty: f64,
    pub drift: DriftMode,
    /// Fewest probes in a piece.
    pub min_count: usize,
    /// Shortest piece (seconds, probe span plus one probe step).
    pub min_len: f64,
    /// Probe spacing (seconds), added to a piece's probe span for `min_len`.
    pub step: f64,
    /// Largest slope accepted (seconds per second); steeper fits are clamped.
    pub max_drift: f64,
    /// Shortest piece (seconds) that may get a slope: drift needs a long stretch to be told apart
    /// from steps and noise.
    pub min_drift_len: f64,
    /// Smallest change (seconds) a slope must make over its piece to be worth modelling.
    pub min_drift_change: f64,
    /// Fewest observations a sloped piece needs (a few probes on both sides of a step fit a steep
    /// slope as well as a step).
    pub min_drift_count: usize,
    /// Neighbouring pieces whose lines stay closer than this (seconds) over both are merged: a
    /// step that small does not matter for sync and only adds a splice.
    pub min_step: f64,
}

/// One piece of [`partition`]: probes `first..=last` (indices into the input) follow
/// `y = level + slope * (t - t0)`, with `t0` the time of the first probe.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Piece {
    pub first: usize,
    pub last: usize,
    pub level: f64,
    pub slope: f64,
}

impl Piece {
    pub fn at(&self, obs: &[Obs], t: f64) -> f64 {
        self.level + self.slope * (t - obs[self.first].t)
    }
}

/// Weighted prefix sums for O(1) least-squares fits of any run.
struct Sums {
    w: Vec<f64>,
    wt: Vec<f64>,
    wtt: Vec<f64>,
    wy: Vec<f64>,
    wty: Vec<f64>,
    wyy: Vec<f64>,
}

impl Sums {
    /// Times relative to the first observation, so the sums keep their precision.
    fn new(obs: &[Obs], scale: f64) -> Self {
        let n = obs.len();
        let t0 = obs.first().map_or(0.0, |o| o.t);
        let mut s = Sums {
            w: vec![0.0; n + 1],
            wt: vec![0.0; n + 1],
            wtt: vec![0.0; n + 1],
            wy: vec![0.0; n + 1],
            wty: vec![0.0; n + 1],
            wyy: vec![0.0; n + 1],
        };
        for (i, o) in obs.iter().enumerate() {
            let (t, y, w) = ((o.t - t0) / 1000.0, o.y / scale, o.w);
            s.w[i + 1] = s.w[i] + w;
            s.wt[i + 1] = s.wt[i] + w * t;
            s.wtt[i + 1] = s.wtt[i] + w * t * t;
            s.wy[i + 1] = s.wy[i] + w * y;
            s.wty[i + 1] = s.wty[i] + w * t * y;
            s.wyy[i + 1] = s.wyy[i] + w * y * y;
        }
        s
    }

    /// (cost, level at mean time, slope per kilosecond, mean time) of the best line through
    /// `i..=j`; `slope` limits the slope (`None`: flat), in noise units per kilosecond.
    fn fit(&self, i: usize, j: usize, slope: Option<f64>) -> (f64, f64, f64, f64) {
        let d = |v: &Vec<f64>| v[j + 1] - v[i];
        let (w, wt, wtt, wy, wty, wyy) =
            (d(&self.w), d(&self.wt), d(&self.wtt), d(&self.wy), d(&self.wty), d(&self.wyy));
        if w <= 0.0 {
            return (0.0, 0.0, 0.0, 0.0);
        }
        let (mt, my) = (wt / w, wy / w);
        let (stt, sty, syy) = (wtt - w * mt * mt, wty - w * mt * my, (wyy - w * my * my).max(0.0));
        let k = match slope {
            Some(max) if stt > 1e-12 => (sty / stt).clamp(-max, max),
            _ => 0.0,
        };
        let cost = (syy - 2.0 * k * sty + k * k * stt).max(0.0);
        (cost, my, k, mt)
    }
}

/// Robust noise scale of a residual series (seconds): the median absolute difference of
/// neighbours, scaled to a standard deviation; at least `floor`.
pub fn noise_scale(obs: &[Obs], floor: f64) -> f64 {
    let d: Vec<f64> = obs.windows(2).map(|w| (w[1].y - w[0].y).abs()).collect();
    if d.is_empty() {
        return floor;
    }
    (median(&d) / (0.6745 * std::f64::consts::SQRT_2)).max(floor)
}

/// Keep observations that at least `need` others within `±window` seconds confirm (within
/// `agree` seconds, after allowing `max_drift` per second of distance). Returns their indices.
pub fn supported(obs: &[Obs], window: f64, agree: f64, need: usize, max_drift: f64) -> Vec<usize> {
    (0..obs.len())
        .filter(|&i| {
            let o = obs[i];
            let lo = obs.partition_point(|x| x.t < o.t - window);
            let hi = obs.partition_point(|x| x.t <= o.t + window);
            (lo..hi).filter(|&j| j != i && (obs[j].y - o.y).abs() <= agree + max_drift * (obs[j].t - o.t).abs()).count()
                >= need
        })
        .collect()
}

/// Optimal partition of time-ordered observations into pieces, each a level with an optional
/// slope: minimises `sum w * (residual / scale)^2 + penalty * pieces (+ drift_penalty per slope)`
/// exactly (dynamic programming over piece ends, O(n^2) with O(1) least-squares costs).
pub fn partition(obs: &[Obs], scale: f64, p: &PartitionParams) -> Vec<Piece> {
    let mut pieces = partition_raw(obs, scale, p);
    // Merge the closest neighbours below `min_step` (refitting the merged piece) until none is left.
    loop {
        let close = (1..pieces.len())
            .map(|k| {
                // The two lines' largest distance over both pieces: a small step between parallel
                // lines, not two slopes meeting at a turning point.
                let (a, b) = (&pieces[k - 1], &pieces[k]);
                let d = |t: f64| (a.at(obs, t) - b.at(obs, t)).abs();
                (k, d(obs[a.first].t).max(d(obs[b.last].t)))
            })
            .filter(|(_, d)| *d < p.min_step)
            .min_by(|x, y| x.1.total_cmp(&y.1));
        let Some((k, _)) = close else { return pieces };
        let (i, j) = (pieces[k - 1].first, pieces[k].last);
        let merged = fit_range(obs, scale, p, i, j);
        pieces.splice(k - 1..=k, [merged]);
    }
}

/// Probes `i..=j` are spread along their span: at least 2 in each third. Two clusters of probes
/// (both sides of a step with nothing measured in between) fit any line, so a slope needs
/// evidence along the way.
fn spread(obs: &[Obs], i: usize, j: usize) -> bool {
    let (t0, t1) = (obs[i].t, obs[j].t);
    let third = (t1 - t0) / 3.0;
    let s = &obs[i..=j];
    (0..3).all(|k| {
        let (a, b) = (t0 + third * k as f64, t0 + third * (k + 1) as f64);
        let lo = s.partition_point(|o| o.t < a);
        let hi = if k == 2 { s.len() } else { s.partition_point(|o| o.t < b) };
        hi - lo >= 2
    })
}

/// The best single piece (flat or sloped, as `p` allows) through `i..=j`.
fn fit_range(obs: &[Obs], scale: f64, p: &PartitionParams, i: usize, j: usize) -> Piece {
    let sums = Sums::new(obs, scale);
    let kmax = p.max_drift * 1000.0 / scale;
    let flat = sums.fit(i, j, None).0;
    let len = obs[j].t - obs[i].t;
    let (cost, _, k, _) = sums.fit(i, j, Some(kmax));
    let sloped = p.drift != DriftMode::Off
        && len + p.step >= p.min_drift_len
        && j + 1 - i >= p.min_drift_count
        && spread(obs, i, j)
        && (k * scale / 1000.0 * len).abs() >= p.min_drift_change
        && (p.drift == DriftMode::On || cost + p.drift_penalty < flat);
    let mut out = vec![];
    push_piece(&mut out, obs, &sums, scale, kmax, i, j, sloped);
    out[0]
}

fn partition_raw(obs: &[Obs], scale: f64, p: &PartitionParams) -> Vec<Piece> {
    let n = obs.len();
    if n == 0 {
        return vec![];
    }
    let sums = Sums::new(obs, scale);
    // Slope limit in noise units per kilosecond.
    let kmax = p.max_drift * 1000.0 / scale;
    let piece_cost = |i: usize, j: usize| -> (f64, bool) {
        let flat = sums.fit(i, j, None).0;
        let len = obs[j].t - obs[i].t;
        if p.drift == DriftMode::Off
            || len + p.step < p.min_drift_len
            || j + 1 - i < p.min_drift_count
            || !spread(obs, i, j)
        {
            return (flat, false);
        }
        let (cost, _, k, _) = sums.fit(i, j, Some(kmax));
        // Slope in seconds per second; too small a change over the piece is not drift.
        if (k * scale / 1000.0 * len).abs() < p.min_drift_change {
            return (flat, false);
        }
        match p.drift {
            DriftMode::On => (cost, true),
            _ => {
                let sloped = cost + p.drift_penalty;
                if sloped < flat { (sloped, true) } else { (flat, false) }
            }
        }
    };
    // Half a second of slack: three probes 10 s apart span 19.99 s, not 20 (window centres).
    let ok = |i: usize, j: usize| j + 1 - i >= p.min_count.max(1) && obs[j].t - obs[i].t + p.step + 0.5 >= p.min_len;
    // best[j]: cost of the best partition of 0..j (exclusive), from[j]: start of its last piece.
    let mut best = vec![f64::INFINITY; n + 1];
    let mut from = vec![usize::MAX; n + 1];
    let mut sloped = vec![false; n + 1];
    best[0] = 0.0;
    for j in 1..=n {
        for i in 0..j {
            if !best[i].is_finite() || !ok(i, j - 1) {
                continue;
            }
            let (c, s) = piece_cost(i, j - 1);
            let total = best[i] + c + p.penalty;
            if total < best[j] {
                best[j] = total;
                from[j] = i;
                sloped[j] = s;
            }
        }
    }
    if !best[n].is_finite() {
        // Too few observations for the constraints: one piece.
        let mut out = vec![];
        push_piece(&mut out, obs, &sums, scale, kmax, 0, n - 1, p.drift == DriftMode::On);
        return out;
    }
    let mut ends = vec![];
    let mut j = n;
    while j > 0 {
        ends.push((from[j], j - 1, sloped[j]));
        j = from[j];
    }
    let mut out = vec![];
    for (i, j, s) in ends.into_iter().rev() {
        push_piece(&mut out, obs, &sums, scale, kmax, i, j, s);
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn push_piece(out: &mut Vec<Piece>, obs: &[Obs], sums: &Sums, scale: f64, kmax: f64, i: usize, j: usize, sloped: bool) {
    let (_, _, k, _) = sums.fit(i, j, sloped.then_some(kmax));
    // Back to seconds. The slope from least squares, the level robustly: the weighted median of
    // the probes about the slope (a mean is pulled by the few probes next to a step, and the step
    // is then placed by the 1 ms envelope with that offset).
    let slope = k * scale / 1000.0;
    let ti = obs[i].t;
    let about: Vec<(f64, f64)> = obs[i..=j].iter().map(|o| (o.y - slope * (o.t - ti), o.w)).collect();
    out.push(Piece { first: i, last: j, level: weighted_median(&about), slope });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ransac_ignores_outliers() {
        let mut pts: Vec<Pt> = (0..50).map(|i| Pt { x: i as f64, y: 2.0 + 0.01 * i as f64, w: 1.0 }).collect();
        pts.push(Pt { x: 10.0, y: 50.0, w: 1.0 });
        pts.push(Pt { x: 20.0, y: -40.0, w: 1.0 });
        let (l, mask, _) = ransac(&pts, 0.05, true).unwrap();
        assert!((l.slope - 0.01).abs() < 1e-9 && (l.intercept - 2.0).abs() < 1e-9);
        assert_eq!(mask.iter().filter(|m| !**m).count(), 2);
    }

    #[test]
    fn levels_detects_steps() {
        let mut pts = vec![];
        for i in 0..20 {
            pts.push((i as f64, if i < 10 { 0.0 } else { 0.08 }));
        }
        pts.insert(5, (4.5, 1.0)); // outlier
        let l = levels(&pts, 0.03, 0.01, 3);
        assert_eq!(l.len(), 2);
        assert!((l[1].level - 0.08).abs() < 1e-9);
        assert_eq!(l[0].count, 10);
    }

    fn params(drift: DriftMode) -> PartitionParams {
        PartitionParams {
            penalty: 60.0,
            drift_penalty: 60.0,
            drift,
            min_count: 3,
            min_len: 30.0,
            step: 10.0,
            max_drift: 5e-4,
            min_drift_len: 300.0,
            min_drift_change: 0.015,
            min_drift_count: 12,
            min_step: 0.012,
        }
    }

    #[test]
    fn partition_finds_steps_and_drift() {
        // 0-1000 s flat at 0, 1000-2000 s at +50 ms, 2000-4000 s drifting -60 ppm from +20 ms;
        // probes every 10 s with a little noise and two strays.
        let mut obs: Vec<Obs> = (0..400)
            .map(|i| {
                let t = i as f64 * 10.0;
                let y = if t < 1000.0 {
                    0.0
                } else if t < 2000.0 {
                    0.05
                } else {
                    0.02 - 60e-6 * (t - 2000.0)
                };
                Obs { t, y: y + 0.001 * ((i * 7 % 5) as f64 - 2.0) / 2.0, w: 1.0 }
            })
            .collect();
        obs[150].y = 0.3;
        obs[310].y = -0.2;
        let keep = supported(&obs, 60.0, 0.015, 2, 5e-4);
        assert_eq!(keep.len(), 398, "the two strays are dropped");
        let obs: Vec<Obs> = keep.iter().map(|&i| obs[i]).collect();
        let pcs = partition(&obs, noise_scale(&obs, 0.004), &params(DriftMode::Auto));
        assert_eq!(pcs.len(), 3, "{pcs:?}");
        assert!(pcs[0].slope == 0.0 && pcs[1].slope == 0.0);
        assert!((pcs[1].level - 0.05).abs() < 0.002);
        assert!((pcs[2].slope + 60e-6).abs() < 3e-6, "{}", pcs[2].slope);
        // Without drift the slope becomes a staircase of flat pieces.
        let flat = partition(&obs, noise_scale(&obs, 0.004), &params(DriftMode::Off));
        assert!(flat.len() > 3 && flat.iter().all(|p| p.slope == 0.0));
        // An infinite penalty gives one piece.
        let one = partition(&obs, 0.004, &PartitionParams { penalty: 1e300, ..params(DriftMode::Off) });
        assert_eq!(one.len(), 1);
    }

    #[test]
    fn a_step_with_few_probes_after_it_is_no_drift() {
        // Flat at -22 ms, then three probes at +158 ms (a credits step): a step, not a slope.
        let mut obs: Vec<Obs> = (0..40).map(|i| Obs { t: 12000.0 + i as f64 * 10.0, y: -0.022, w: 1.0 }).collect();
        obs.extend((0..11).map(|i| Obs { t: 12850.0 + i as f64 * 22.0, y: -0.022, w: 1.0 }));
        obs.extend([13587.0, 13597.0, 13607.0].iter().map(|&t| Obs { t, y: 0.158, w: 1.0 }));
        let pcs = partition(&obs, 0.004, &params(DriftMode::Auto));
        assert_eq!(pcs.len(), 2, "{pcs:?}");
        assert!(pcs.iter().all(|p| p.slope == 0.0));
        assert!((pcs[1].level - 0.158).abs() < 1e-9);
    }

    #[test]
    fn small_steps_are_merged() {
        // A 6 ms step between two flat halves is below `min_step`.
        let obs: Vec<Obs> =
            (0..200).map(|i| Obs { t: i as f64 * 10.0, y: if i < 100 { 0.0 } else { 0.006 }, w: 1.0 }).collect();
        let pcs = partition(&obs, 0.0005, &params(DriftMode::Off));
        assert_eq!(pcs.len(), 1);
    }
}
