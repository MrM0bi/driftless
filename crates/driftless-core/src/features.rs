//! Envelope post-processing: detrending, decimation and time warping.

/// Subtract a centred moving average of `win` samples (removes loudness/mix level differences,
/// keeps transients). Uses prefix sums, O(n).
pub fn detrend(x: &[f32], win: usize) -> Vec<f32> {
    let n = x.len();
    let half = (win / 2).max(1);
    let mut pre = vec![0f64; n + 1];
    for i in 0..n {
        pre[i + 1] = pre[i] + x[i] as f64;
    }
    (0..n)
        .map(|i| {
            let a = i.saturating_sub(half);
            let b = (i + half + 1).min(n);
            x[i] - ((pre[b] - pre[a]) / (b - a) as f64) as f32
        })
        .collect()
}

/// Average consecutive groups of `factor` samples.
pub fn decimate(x: &[f32], factor: usize) -> Vec<f32> {
    x.chunks(factor).map(|c| c.iter().sum::<f32>() / c.len() as f32).collect()
}

/// Resample a donor signal onto the target time scale for a playback speed factor `speed`
/// (donor audio played `speed` times faster): `y[j] = x(j * speed)`, linear interpolation.
pub fn warp(x: &[f32], speed: f64) -> Vec<f32> {
    if (speed - 1.0).abs() < 1e-12 {
        return x.to_vec();
    }
    let n = ((x.len() - 1) as f64 / speed).floor() as usize + 1;
    (0..n)
        .map(|j| {
            let p = j as f64 * speed;
            let i = p.floor() as usize;
            let f = (p - i as f64) as f32;
            let a = x[i];
            let b = *x.get(i + 1).unwrap_or(&a);
            a + (b - a) * f
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn warp_identity_and_speedup() {
        let x: Vec<f32> = (0..1001).map(|i| i as f32).collect();
        assert_eq!(warp(&x, 1.0), x);
        let y = warp(&x, 2.0);
        assert_eq!(y.len(), 501);
        assert_eq!(y[10], 20.0);
    }

    #[test]
    fn detrend_removes_constant() {
        let x = vec![5.0f32; 100];
        assert!(detrend(&x, 10).iter().all(|v| v.abs() < 1e-5));
    }
}
