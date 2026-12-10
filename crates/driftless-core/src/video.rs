//! Picture checks: place a cut scene frame-accurately by matching the donor's video to the
//! target's.
//!
//! A scene cut from the donor is a stretch `[s, s + L]` of the target the donor lacks; the donor
//! is continuous across it. Before `s` the target matches the donor under the offset before the
//! gap, after `s + L` under the offset after it. For every candidate `s` the mismatch of both parts
//! is summed; the minimum is the cut, to the frame. Frames are compared as small normalised
//! thumbnails with black bars removed, so different resolutions, crops and grading still match.
//! (Small edit steps are *not* snapped to the picture: J-cuts move the audio edit away from the
//! picture cut, see docs/algorithm.md.)

use crate::{Progress, Tools};
use anyhow::{Context, Result};
use std::io::Read;
use std::path::Path;
use std::process::Stdio;

const W: usize = 128;
const H: usize = 72;
/// Thumbnail grid after cropping.
const GW: usize = 32;
const GH: usize = 18;

/// Normalised thumbnails of consecutive frames from `t0` at `fps`.
pub struct Frames {
    pub t0: f64,
    pub fps: f64,
    /// Zero-mean, unit-norm vectors (all zeros for flat frames).
    pub thumbs: Vec<Vec<f32>>,
}

impl Frames {
    /// Thumbnail nearest to time `t`.
    fn at(&self, t: f64) -> Option<&[f32]> {
        let k = ((t - self.t0) * self.fps).round();
        (k >= 0.0).then(|| self.thumbs.get(k as usize).map(|v| v.as_slice())).flatten()
    }
}

/// Decode `dur` seconds of the first video stream from `start` as 128x72 grey frames.
pub fn decode(tools: &Tools, path: &Path, start: f64, dur: f64, fps: f64) -> Result<Frames> {
    let mut child = tools
        .ffmpeg()
        .args(["-ss", &format!("{:.3}", start.max(0.0)), "-t", &format!("{dur:.3}"), "-i"])
        .arg(path)
        .args(["-map", "0:V:0", "-an", "-sn", "-dn"])
        .args(["-vf", &format!("fps={fps:.6},scale={W}:{H}:flags=area,format=gray")])
        .args(["-f", "rawvideo", "pipe:1"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .context("failed to start ffmpeg (video decode)")?;
    let mut raw = Vec::new();
    child.stdout.take().unwrap().read_to_end(&mut raw)?;
    child.wait()?;
    let frames: Vec<&[u8]> = raw.chunks_exact(W * H).collect();
    Ok(Frames { t0: start.max(0.0), fps, thumbs: thumbnails(&frames) })
}

/// Crop rows/columns that stay dark in every frame (letterbox, pillarbox), average the rest down to
/// a GWxGH grid and normalise each frame.
fn thumbnails(frames: &[&[u8]]) -> Vec<Vec<f32>> {
    if frames.is_empty() {
        return vec![];
    }
    let bright_row = |y: usize| frames.iter().any(|f| f[y * W..(y + 1) * W].iter().any(|&p| p > 40));
    let bright_col = |x: usize| frames.iter().any(|f| (0..H).any(|y| f[y * W + x] > 40));
    let (y0, y1) = ((0..H).find(|&y| bright_row(y)).unwrap_or(0), (0..H).rfind(|&y| bright_row(y)).unwrap_or(H - 1));
    let (x0, x1) = ((0..W).find(|&x| bright_col(x)).unwrap_or(0), (0..W).rfind(|&x| bright_col(x)).unwrap_or(W - 1));
    let (ch, cw) = ((y1 + 1 - y0).max(GH), (x1 + 1 - x0).max(GW));
    frames
        .iter()
        .map(|f| {
            let mut v = vec![0f32; GW * GH];
            for gy in 0..GH {
                for gx in 0..GW {
                    let (ya, yb) = (y0 + gy * ch / GH, y0 + (gy + 1) * ch / GH);
                    let (xa, xb) = (x0 + gx * cw / GW, x0 + (gx + 1) * cw / GW);
                    let (mut s, mut n) = (0f32, 0f32);
                    for y in ya..yb.min(H) {
                        for x in xa..xb.min(W) {
                            s += f[y * W + x] as f32;
                            n += 1.0;
                        }
                    }
                    v[gy * GW + gx] = if n > 0.0 { s / n } else { 0.0 };
                }
            }
            let mean = v.iter().sum::<f32>() / v.len() as f32;
            v.iter_mut().for_each(|x| *x -= mean);
            let norm = v.iter().map(|x| x * x).sum::<f32>().sqrt();
            if norm > 1e-3 * v.len() as f32 {
                v.iter_mut().for_each(|x| *x /= norm);
            } else {
                v.iter_mut().for_each(|x| *x = 0.0);
            }
            v
        })
        .collect()
}

/// Cosine distance in 0..2 (0 = same picture); 0.5 when either frame is flat (no information).
fn distance(a: &[f32], b: &[f32]) -> f32 {
    let dot: f32 = a.iter().zip(b).map(|(x, y)| x * y).sum();
    let flat = |v: &[f32]| v.iter().all(|x| *x == 0.0);
    if flat(a) || flat(b) { 0.5 } else { 1.0 - dot }
}

/// A cut scene placed by the picture.
#[derive(Clone, Debug)]
pub struct Placement {
    /// Gap start on the target timeline (the gap is `[start, start + len]`).
    pub start: f64,
    /// Mean frame distance of the 2 s before the gap (donor at the earlier offset) and after it
    /// (donor at the later offset); 0 = identical pictures.
    pub before: f64,
    pub after: f64,
    /// How much worse the best placement half a second away is (mean extra distance per frame).
    pub margin: f64,
}

/// Search the start of a cut scene of length `len` within `[g0, g1 - len]` (target time).
/// `off1`/`off2` are the offsets before/after the gap, `speed` the donor speed factor.
#[allow(clippy::too_many_arguments)]
pub fn place_cut(
    tools: &Tools,
    target: &crate::MediaInfo,
    donor: &crate::MediaInfo,
    speed: f64,
    off1: f64,
    off2: f64,
    g0: f64,
    g1: f64,
    progress: &dyn Progress,
) -> Result<Option<Placement>> {
    let (Some(tf), Some(df)) = (target.fps(), donor.fps()) else { return Ok(None) };
    let len = off2 - off1;
    if len <= 0.0 || g1 - g0 < len {
        return Ok(None);
    }
    let ctx = 6.0;
    let (w0, w1) = ((g0 - ctx).max(0.0), g1 + ctx);
    let t = decode(tools, &target.path, w0, w1 - w0, tf.to_f64())?;
    progress.check()?;
    // The donor is continuous across the gap: from (w0 - off1) to (w1 - off2), in donor time.
    let (d0, d1) = ((w0 - off1) * speed - 1.0, (w1 - off2) * speed + 1.0);
    let d = decode(tools, &donor.path, d0, d1 - d0, df.to_f64())?;
    progress.check()?;
    Ok(place(&t, &d, speed, off1, off2, g0, g1))
}

/// The search itself, on decoded frames (separate for tests).
///
/// The offsets come from the audio. Releases can differ in how their picture sits relative to
/// their sound (container delays, a frame or two), so the picture lag is measured first on the
/// frames outside `[g0, g1]` and the donor frames are compared with it. The result is the cut in
/// the target's picture, which is the cut in target time: the target's picture and sound are in
/// sync with each other, and an editor cuts both at the same moment of content.
fn place(t: &Frames, d: &Frames, speed: f64, off1: f64, off2: f64, g0: f64, g1: f64) -> Option<Placement> {
    let n = t.thumbs.len();
    if n < 10 {
        return None;
    }
    let time = |k: usize| t.t0 + k as f64 / t.fps;
    let outside = |off_a: f64, off_b: f64| -> f64 {
        let v: Vec<f64> = (0..n)
            .filter_map(|k| {
                let tk = time(k);
                let off = if tk < g0 {
                    off_a
                } else if tk > g1 {
                    off_b
                } else {
                    return None;
                };
                d.at((tk - off) * speed).map(|dv| distance(&t.thumbs[k], dv) as f64)
            })
            .collect();
        if v.is_empty() { f64::INFINITY } else { v.iter().sum::<f64>() / v.len() as f64 }
    };
    let steps = (0.5 * t.fps).round() as i64;
    let lag = (-steps..=steps)
        .map(|i| i as f64 / t.fps)
        .min_by(|a, b| outside(off1 + a, off2 + a).total_cmp(&outside(off1 + b, off2 + b)))
        .unwrap_or(0.0);
    place_at(t, d, speed, off1 + lag, off2 + lag, g0, g1)
}

fn place_at(t: &Frames, d: &Frames, speed: f64, off1: f64, off2: f64, g0: f64, g1: f64) -> Option<Placement> {
    let len = off2 - off1;
    let n = t.thumbs.len();
    let time = |k: usize| t.t0 + k as f64 / t.fps;
    let cost = |k: usize, off: f64| -> f64 {
        match d.at((time(k) - off) * speed) {
            Some(dv) => distance(&t.thumbs[k], dv) as f64,
            None => 0.5,
        }
    };
    let c1: Vec<f64> = (0..n).map(|k| cost(k, off1)).collect();
    let c2: Vec<f64> = (0..n).map(|k| cost(k, off2)).collect();
    // prefix sums: p1[k] = sum c1[..k]; s2[k] = sum c2[k..]
    let mut p1 = vec![0.0; n + 1];
    for k in 0..n {
        p1[k + 1] = p1[k] + c1[k];
    }
    let mut s2 = vec![0.0; n + 1];
    for k in (0..n).rev() {
        s2[k] = s2[k + 1] + c2[k];
    }
    let lf = (len * t.fps).round() as usize;
    let k_of = |x: f64| (((x - t.t0) * t.fps).round().max(0.0) as usize).min(n);
    let (ka, kb) = (k_of(g0), k_of(g1 - len));
    if kb <= ka || kb + lf > n {
        return None;
    }
    let total = |k: usize| p1[k] + s2[(k + lf).min(n)];
    let best = (ka..=kb).min_by(|&a, &b| total(a).total_cmp(&total(b)))?;
    let half = (0.5 * t.fps) as usize;
    let second = (ka..=kb).filter(|&k| k.abs_diff(best) > half).map(total).min_by(|a, b| a.total_cmp(b));
    let margin = second.map(|s| (s - total(best)) / half.max(1) as f64).unwrap_or(0.0);
    let near = (2.0 * t.fps) as usize;
    let before: Vec<f64> = c1[best.saturating_sub(near)..best].to_vec();
    let after: Vec<f64> = c2[(best + lf).min(n)..(best + lf + near).min(n)].to_vec();
    let mean = |v: &[f64]| if v.is_empty() { 1.0 } else { v.iter().sum::<f64>() / v.len() as f64 };
    Some(Placement { start: time(best), before: mean(&before), after: mean(&after), margin })
}

/// Whether a placement is trustworthy: the pictures on *both* sides of the gap match the donor
/// under their offsets, and the cut is distinct. (Southpaw's credits move 6.8 s in the audio only:
/// the picture keeps matching the earlier offset, so the after side fails and the audio placement
/// stays.)
pub fn convincing(p: &Placement) -> bool {
    p.before < 0.3 && p.after < 0.3 && p.margin > 0.15
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A "film" of scenes: each frame a random-ish pattern fixed per scene, slightly moving.
    fn frame(scene: usize, k: usize) -> Vec<f32> {
        let mut v: Vec<f32> = (0..GW * GH)
            .map(|i| (((i * 7919 + scene * 104729) % 251) as f32 / 251.0) + 0.002 * (k % 5) as f32)
            .collect();
        let mean = v.iter().sum::<f32>() / v.len() as f32;
        v.iter_mut().for_each(|x| *x -= mean);
        let norm = v.iter().map(|x| x * x).sum::<f32>().sqrt();
        v.iter_mut().for_each(|x| *x /= norm);
        v
    }

    #[test]
    fn measures_the_picture_lag_between_releases() {
        // As below, but the donor's picture runs 0.3 s early against its sound, so the audio
        // offsets are 0.3 s off for the picture; the cut is still found in the target's picture.
        let fps = 10.0;
        let scene_of = |t: f64| (t / 3.0) as usize;
        let lag = 0.3;
        let d = Frames { t0: 0.0, fps, thumbs: (0..600).map(|k| frame(scene_of(k as f64 / fps + lag), k)).collect() };
        let (off1, len) = (5.0, 4.0);
        let cut = 20.3 + off1;
        let tthumbs: Vec<Vec<f32>> = (0..700)
            .map(|k| {
                let t = k as f64 / fps;
                if t < cut {
                    frame(scene_of(t - off1), k)
                } else if t < cut + len {
                    frame(999, k)
                } else {
                    frame(scene_of(t - off1 - len), k)
                }
            })
            .collect();
        let t = Frames { t0: 0.0, fps, thumbs: tthumbs };
        let p = place(&t, &d, 1.0, off1, off1 + len, cut - 6.0, cut + len + 6.0).unwrap();
        assert!((p.start - cut).abs() <= 0.1 + 1e-9, "placed at {} instead of {cut}", p.start);
    }

    #[test]
    fn places_a_removed_scene_to_the_frame() {
        // Donor: scene changes every 3 s at 10 fps. Target: the donor with 4 s (40 frames) of a
        // foreign scene inserted at donor time 20.3 s, i.e. target time 20.3 + off1.
        let fps = 10.0;
        let scene_of = |t: f64| (t / 3.0) as usize;
        let d = Frames { t0: 0.0, fps, thumbs: (0..600).map(|k| frame(scene_of(k as f64 / fps), k)).collect() };
        let (off1, len) = (5.0, 4.0);
        let cut = 20.3 + off1;
        let tthumbs: Vec<Vec<f32>> = (0..700)
            .map(|k| {
                let t = k as f64 / fps;
                if t < cut {
                    frame(scene_of(t - off1), k)
                } else if t < cut + len {
                    frame(999, k)
                } else {
                    frame(scene_of(t - off1 - len), k)
                }
            })
            .collect();
        let t = Frames { t0: 0.0, fps, thumbs: tthumbs };
        let p = place(&t, &d, 1.0, off1, off1 + len, cut - 6.0, cut + len + 6.0).unwrap();
        assert!((p.start - cut).abs() <= 0.1 + 1e-9, "placed at {} instead of {cut}", p.start);
        assert!(convincing(&p), "{p:?}");
    }
}
