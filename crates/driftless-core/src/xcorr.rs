//! Normalised cross-correlation (Pearson per lag) via FFT.

use realfft::{RealFftPlanner, num_complex::Complex};
use std::cell::RefCell;

thread_local! {
    static PLANNER: RefCell<RealFftPlanner<f64>> = RefCell::new(RealFftPlanner::new());
}

/// Best alignment of a template inside a search signal.
#[derive(Clone, Copy, Debug)]
pub struct Match {
    /// Offset of the template start inside the search signal, in samples (sub-sample precision).
    pub lag: f64,
    /// Pearson correlation at the peak (-1..1).
    pub r: f64,
    /// Best correlation outside the exclusion zone around the peak (ambiguity measure).
    pub r2: f64,
}

impl Match {
    /// Peak sharpness: how much the best peak stands out against the runner-up.
    pub fn ratio(&self) -> f64 {
        if self.r2 <= 1e-6 { 10.0 } else { (self.r / self.r2).min(10.0) }
    }
}

/// A search signal with precomputed spectrum and prefix sums, reusable for many templates.
pub struct Searcher {
    len: usize,
    n_fft: usize,
    spec: Vec<Complex<f64>>,
    pre1: Vec<f64>,
    pre2: Vec<f64>,
}

impl Searcher {
    /// `max_template` bounds the template length used with [`Searcher::find`].
    pub fn new(search: &[f32], max_template: usize) -> Self {
        let n_fft = (search.len() + max_template).next_power_of_two();
        let mut buf = vec![0f64; n_fft];
        for (b, &x) in buf.iter_mut().zip(search) {
            *b = x as f64;
        }
        let spec = PLANNER.with(|p| {
            let fft = p.borrow_mut().plan_fft_forward(n_fft);
            let mut out = fft.make_output_vec();
            fft.process(&mut buf, &mut out).expect("fft");
            out
        });
        let mut pre1 = vec![0f64; search.len() + 1];
        let mut pre2 = vec![0f64; search.len() + 1];
        for (i, &x) in search.iter().enumerate() {
            pre1[i + 1] = pre1[i] + x as f64;
            pre2[i + 1] = pre2[i] + (x as f64) * (x as f64);
        }
        Searcher { len: search.len(), n_fft, spec, pre1, pre2 }
    }

    /// Pearson correlation for every lag `k` in `0..=len-template.len()`; the peak and runner-up
    /// (outside `exclusion` samples of the peak). `None` for flat templates or too-short searches.
    pub fn find(&self, template: &[f32], exclusion: usize) -> Option<Match> {
        let l = template.len();
        if l < 2 || l > self.len || self.len + l > self.n_fft {
            return None;
        }
        let mean = template.iter().map(|&x| x as f64).sum::<f64>() / l as f64;
        let mut buf = vec![0f64; self.n_fft];
        let mut tnorm = 0f64;
        for (b, &x) in buf.iter_mut().zip(template) {
            *b = x as f64 - mean;
            tnorm += *b * *b;
        }
        if tnorm < 1e-9 {
            return None;
        }
        let tnorm = tnorm.sqrt();
        let corr = PLANNER.with(|p| {
            let mut p = p.borrow_mut();
            let fwd = p.plan_fft_forward(self.n_fft);
            let inv = p.plan_fft_inverse(self.n_fft);
            let mut t = fwd.make_output_vec();
            fwd.process(&mut buf, &mut t).expect("fft");
            // corr[k] = sum_i t[i] s[i+k]  <=>  S * conj(T)
            for (a, b) in t.iter_mut().zip(&self.spec) {
                *a = b * a.conj();
            }
            let mut out = inv.make_output_vec();
            inv.process(&mut t, &mut out).expect("ifft");
            out
        });
        let scale = 1.0 / self.n_fft as f64;
        let lags = self.len - l + 1;
        let r: Vec<f64> = (0..lags)
            .map(|k| {
                let s1 = self.pre1[k + l] - self.pre1[k];
                let s2 = self.pre2[k + l] - self.pre2[k];
                let var = s2 - s1 * s1 / l as f64;
                if var <= 1e-9 { 0.0 } else { corr[k] * scale / (tnorm * var.sqrt()) }
            })
            .collect();
        let (best, &rb) = r.iter().enumerate().max_by(|a, b| a.1.total_cmp(b.1))?;
        let r2 =
            r.iter().enumerate().filter(|(k, _)| k.abs_diff(best) > exclusion).map(|(_, &v)| v).fold(0f64, f64::max);
        // Parabolic interpolation around the peak.
        let mut lag = best as f64;
        if best > 0 && best + 1 < lags {
            let (a, b, c) = (r[best - 1], rb, r[best + 1]);
            let d = a - 2.0 * b + c;
            if d < 0.0 {
                lag += (0.5 * (a - c) / d).clamp(-0.5, 0.5);
            }
        }
        Some(Match { lag, r: rb, r2 })
    }
}

/// One-shot search.
pub fn find(template: &[f32], search: &[f32], exclusion: usize) -> Option<Match> {
    Searcher::new(search, template.len()).find(template, exclusion)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn noise(n: usize, seed: u64) -> Vec<f32> {
        let mut s = seed;
        (0..n)
            .map(|_| {
                s = s.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                ((s >> 33) as f32 / (1u64 << 31) as f32) - 0.5
            })
            .collect()
    }

    #[test]
    fn finds_embedded_template() {
        let s = noise(10_000, 7);
        let t = s[3210..4210].to_vec();
        let m = find(&t, &s, 50).unwrap();
        assert!((m.lag - 3210.0).abs() < 0.01, "{m:?}");
        assert!(m.r > 0.999);
        assert!(m.ratio() > 3.0);
    }
}
