//! Decode an audio stream through an ffmpeg pipe into an analysis envelope.
//!
//! ffmpeg delivers mono 8 kHz f32, high-passed at 100 Hz (the resampler's anti-alias filter is the
//! upper band edge, ~3.8 kHz). The envelope is log energy over 2 ms windows at a 1 ms hop.
//!
//! Tracks with two or more channels also yield a side envelope from the same pass: `c0 - c1`
//! (left minus right) cancels what is panned to the centre, which in a stereo mix is mostly the
//! dialogue, and keeps the stereo music and effects that a dub shares with the original. It is
//! log energy over 20 ms, which tolerates the different compression of another mix.
//!
//! Timeline: `aresample=async=1:first_pts=0` pads/trims so sample 0 is container time 0. Without
//! it a delayed track (MKV with a start offset) decodes from its first packet and the delay is lost.

use crate::probe::AudioStream;
use crate::{Progress, Tools};
use anyhow::{Context, Result, bail};
use std::io::{BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::Stdio;

pub const DECODE_RATE: u32 = 8000;
/// Envelope samples per second (1 ms resolution).
pub const ENV_RATE: f64 = 1000.0;
const HOP: usize = (DECODE_RATE as usize) / (ENV_RATE as usize);
/// Bump when the envelope definition changes so stale cache files are ignored.
const CACHE_VERSION: u32 = 1;

/// Window of the side envelope in envelope samples (20 ms).
const SIDE_WINDOW: usize = 20;
/// A side signal this far below the mix (energy ratio) is treated as absent: dual mono, or a
/// stereo track carrying a mono mix.
const SIDE_MIN_RATIO: f64 = 1e-3;

/// Log-energy envelopes on the stream's container timeline.
#[derive(Clone, Debug)]
pub struct Envelope {
    /// The whole mix (all channels downmixed).
    pub data: Vec<f32>,
    /// Left minus right, same length as `data`; `None` for mono tracks and near-silent sides.
    pub side: Option<Vec<f32>>,
}

impl Envelope {
    pub fn duration(&self) -> f64 {
        self.data.len() as f64 / ENV_RATE
    }
}

/// Where cached envelopes live; `None` disables caching.
pub fn default_cache_dir() -> Option<PathBuf> {
    dirs::cache_dir().map(|d| d.join("driftless"))
}

/// The filter every decode starts with: `aresample=async=1:first_pts=0` puts sample 0 at container
/// time 0 (a delayed track keeps its delay), then the priming the installed ffmpeg leaves in
/// although a player drops it is cut off (`AudioStream::priming`).
pub fn lead_filter(priming: u32) -> String {
    let mut f = "aresample=async=1:first_pts=0".to_string();
    if priming > 0 {
        f.push_str(&format!(",atrim=start_sample={priming},asetpts=PTS-STARTPTS"));
    }
    f
}

/// Envelopes of audio `stream` of `path` (a side envelope needs two or more channels).
/// `duration_hint` drives progress.
pub fn envelope(
    tools: &Tools,
    path: &Path,
    stream: &AudioStream,
    duration_hint: f64,
    cache: Option<&Path>,
    progress: &dyn Progress,
) -> Result<Envelope> {
    let (order, priming) = (stream.order, stream.priming);
    let stereo = stream.channels >= 2;
    let key = cache.and_then(|dir| {
        cache_key(path, order, priming).map(|k| (dir.join(format!("env-{k}.f32")), dir.join(format!("side-{k}.f32"))))
    });
    if let Some((f, fs)) = &key {
        if let Ok(bytes) = std::fs::read(f) {
            // An empty side file records "no usable side".
            let side = if stereo {
                std::fs::read(fs).ok().map(|b| (!b.is_empty()).then(|| bytes_to_f32(&b)))
            } else {
                Some(None)
            };
            if let Some(side) = side {
                progress.info(&format!("using cached envelope for {}", name(path)));
                return Ok(Envelope { data: bytes_to_f32(&bytes), side });
            }
        }
    }

    let env = match decode(tools, path, order, priming, stereo, duration_hint, progress) {
        // A channel layout the side filter cannot handle: fall back to the mix alone.
        Err(e) if stereo && e.downcast_ref::<crate::progress::Cancelled>().is_none() => {
            decode(tools, path, order, priming, false, duration_hint, progress)?
        }
        r => r?,
    };

    if let Some((f, fs)) = &key {
        // A cache write failure is not worth failing the run for.
        let _ = write_atomic(f, &f32_to_bytes(&env.data));
        if stereo {
            let _ = write_atomic(fs, &env.side.as_deref().map(f32_to_bytes).unwrap_or_default());
        }
    }
    Ok(env)
}

fn write_atomic(f: &Path, bytes: &[u8]) -> std::io::Result<()> {
    std::fs::create_dir_all(f.parent().unwrap())?;
    let tmp = f.with_extension("tmp");
    let mut w = std::fs::File::create(&tmp)?;
    w.write_all(bytes)?;
    drop(w);
    std::fs::rename(&tmp, f)
}

fn decode(
    tools: &Tools,
    path: &Path,
    order: usize,
    priming: u32,
    side: bool,
    duration_hint: f64,
    progress: &dyn Progress,
) -> Result<Envelope> {
    let lead = lead_filter(priming);
    let mut cmd = tools.ffmpeg();
    cmd.arg("-i").arg(path);
    if side {
        // One pass, two output channels: the downmixed mix (as `-ac 1` makes it) and left minus right.
        cmd.args([
            "-filter_complex",
            &format!(
                "[0:a:{order}]{lead},highpass=f=100,asplit=2[m][s];\
                 [m]aformat=channel_layouts=mono[mm];[s]pan=mono|c0=c0-c1[ss];[mm][ss]amerge=inputs=2[out]"
            ),
            "-map",
            "[out]",
        ]);
    } else {
        cmd.args(["-map", &format!("0:a:{order}"), "-vn", "-sn", "-dn"])
            .args(["-af", &format!("{lead},highpass=f=100")])
            .args(["-ac", "1"]);
    }
    let mut child = cmd
        .args(["-ar", &DECODE_RATE.to_string(), "-f", "f32le", "pipe:1"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("failed to start ffmpeg")?;
    let stderr = child.stderr.take().unwrap();
    let err_thread = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = BufReader::new(stderr).read_to_string(&mut s);
        s
    });

    let ch = if side { 2 } else { 1 };
    let frame = HOP * 4 * ch;
    let mut reader = BufReader::with_capacity(1 << 20, child.stdout.take().unwrap());
    let mut buf = vec![0u8; frame * 4096];
    let mut pending: Vec<u8> = Vec::new();
    let mut mix_energy: Vec<f32> = Vec::new();
    let mut side_energy: Vec<f32> = Vec::new();
    let expected_blocks = (duration_hint * ENV_RATE).max(1.0);
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        pending.extend_from_slice(&buf[..n]);
        let whole = pending.len() / frame * frame;
        for chunk in pending[..whole].chunks_exact(frame) {
            let (mut e, mut es) = (0f32, 0f32);
            for (i, b) in chunk.chunks_exact(4).enumerate() {
                let x = f32::from_le_bytes([b[0], b[1], b[2], b[3]]);
                if i % ch == 0 {
                    e += x * x;
                } else {
                    es += x * x;
                }
            }
            mix_energy.push(e);
            if side {
                side_energy.push(es);
            }
        }
        pending.drain(..whole);
        if mix_energy.len() % 50_000 < 4096 {
            progress.fraction(mix_energy.len() as f64 / expected_blocks);
            if progress.cancelled() {
                let _ = child.kill();
                let _ = child.wait();
                return Err(crate::progress::Cancelled.into());
            }
        }
    }
    let status = child.wait()?;
    let err = err_thread.join().unwrap_or_default();
    if !status.success() {
        bail!("ffmpeg failed decoding {}: {}", path.display(), err.trim());
    }
    if mix_energy.len() < 10 {
        bail!("no audio decoded from {} stream a:{order}", path.display());
    }
    progress.fraction(1.0);
    // 2 ms window (two 1 ms blocks) at a 1 ms hop, as log energy with a -70 dB floor.
    let data = log_energy(&mix_energy, 2);
    let side = side.then(|| side_envelope(&mix_energy, &side_energy)).flatten();
    Ok(Envelope { data, side })
}

/// Log energy (-70 dB floor) of 1 ms block energies over a centred window of `win` blocks.
fn log_energy(blocks: &[f32], win: usize) -> Vec<f32> {
    let n = blocks.len();
    let mut pre = vec![0f64; n + 1];
    for i in 0..n {
        pre[i + 1] = pre[i] + blocks[i] as f64;
    }
    let (before, after) = ((win - 1) / 2, win / 2 + 1);
    (0..n)
        .map(|i| {
            let (a, b) = (i.saturating_sub(before), (i + after).min(n));
            // Edges keep the window's mean energy over the blocks that exist.
            let e = (pre[b] - pre[a]) / ((b - a) * HOP) as f64;
            (1e-7 + e as f32).ln()
        })
        .collect()
}

/// The side envelope, or `None` when the side carries almost nothing (dual mono).
fn side_envelope(mix: &[f32], side: &[f32]) -> Option<Vec<f32>> {
    let total = |v: &[f32]| v.iter().map(|&x| x as f64).sum::<f64>();
    (total(side) > total(mix) * SIDE_MIN_RATIO).then(|| log_energy(side, SIDE_WINDOW))
}

fn name(p: &Path) -> String {
    p.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
}

/// Stable FNV-1a over path, size, mtime, stream and envelope version.
fn cache_key(path: &Path, order: usize, priming: u32) -> Option<String> {
    let meta = std::fs::metadata(path).ok()?;
    let mtime = meta.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs();
    let abs = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    // A trimmed priming is part of the key (the trim depends on the installed ffmpeg).
    let key = format!("{}|{}|{}|{}|{}|{priming}", abs.display(), meta.len(), mtime, order, CACHE_VERSION);
    let mut h: u64 = 0xcbf29ce484222325;
    for b in key.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    Some(format!("{h:016x}"))
}

fn bytes_to_f32(b: &[u8]) -> Vec<f32> {
    b.chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect()
}

fn f32_to_bytes(v: &[f32]) -> Vec<u8> {
    v.iter().flat_map(|x| x.to_le_bytes()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn log_energy_windows() {
        // Two-block window: block i and i+1 (the last block alone at the end).
        let e = log_energy(&[8.0, 24.0, 0.0], 2);
        let v = |m: f64| (1e-7 + (m / HOP as f64) as f32).ln();
        assert!((e[0] - v(16.0)).abs() < 1e-6);
        assert!((e[1] - v(12.0)).abs() < 1e-6);
        assert!((e[2] - v(0.0)).abs() < 1e-6);
        assert_eq!(log_energy(&[1.0; 50], SIDE_WINDOW).len(), 50);
    }

    #[test]
    fn lead_filter_trims_priming() {
        assert_eq!(lead_filter(0), "aresample=async=1:first_pts=0");
        assert_eq!(lead_filter(1024), "aresample=async=1:first_pts=0,atrim=start_sample=1024,asetpts=PTS-STARTPTS");
    }

    #[test]
    fn quiet_side_is_dropped() {
        let mix = vec![1.0f32; 100];
        assert!(side_envelope(&mix, &[1e-5; 100]).is_none());
        assert!(side_envelope(&mix, &[0.1; 100]).is_some());
    }
}
