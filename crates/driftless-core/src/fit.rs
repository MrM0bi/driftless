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
}
