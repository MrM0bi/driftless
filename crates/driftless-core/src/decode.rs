//! Decode an audio stream through an ffmpeg pipe into an analysis envelope.
//!
//! ffmpeg delivers mono 8 kHz f32, high-passed at 100 Hz (the resampler's anti-alias filter is the
//! upper band edge, ~3.8 kHz). The envelope is log energy over 2 ms windows at a 1 ms hop.
//!
//! Timeline: `aresample=async=1:first_pts=0` pads/trims so sample 0 is container time 0. Without
//! it a delayed track (MKV with a start offset) decodes from its first packet and the delay is lost.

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

/// Log-energy envelope on the stream's container timeline.
#[derive(Clone, Debug)]
pub struct Envelope {
    pub data: Vec<f32>,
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

/// Envelope of audio stream `order` (`0:a:order`) of `path`. `duration_hint` drives progress.
pub fn envelope(
    tools: &Tools,
    path: &Path,
    order: usize,
    duration_hint: f64,
    cache: Option<&Path>,
    progress: &dyn Progress,
) -> Result<Envelope> {
    let cache_file = cache.and_then(|dir| cache_key(path, order).map(|k| dir.join(format!("env-{k}.f32"))));
    if let Some(f) = &cache_file {
        if let Ok(bytes) = std::fs::read(f) {
            progress.info(&format!("using cached envelope for {}", name(path)));
            return Ok(Envelope { data: bytes_to_f32(&bytes) });
        }
    }

    let mut child = tools
        .ffmpeg()
        .arg("-i")
        .arg(path)
        .args(["-map", &format!("0:a:{order}"), "-vn", "-sn", "-dn"])
        .args(["-af", "aresample=async=1:first_pts=0,highpass=f=100"])
        .args(["-ac", "1", "-ar", &DECODE_RATE.to_string(), "-f", "f32le", "pipe:1"])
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

    let mut reader = BufReader::with_capacity(1 << 20, child.stdout.take().unwrap());
    let mut buf = vec![0u8; HOP * 4 * 4096];
    let mut pending: Vec<u8> = Vec::new();
    let mut block_energy: Vec<f32> = Vec::new();
    let expected_blocks = (duration_hint * ENV_RATE).max(1.0);
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        pending.extend_from_slice(&buf[..n]);
        let whole = pending.len() / (HOP * 4) * (HOP * 4);
        for chunk in pending[..whole].chunks_exact(HOP * 4) {
            let e: f32 = chunk
                .chunks_exact(4)
                .map(|b| {
                    let x = f32::from_le_bytes([b[0], b[1], b[2], b[3]]);
                    x * x
                })
                .sum();
            block_energy.push(e);
        }
        pending.drain(..whole);
        if block_energy.len() % 50_000 < 4096 {
            progress.fraction(block_energy.len() as f64 / expected_blocks);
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
    if block_energy.len() < 10 {
        bail!("no audio decoded from {} stream a:{order}", path.display());
    }
    // 2 ms window (two 1 ms blocks) at a 1 ms hop, as log energy with a -70 dB floor.
    let norm = 1.0 / (2 * HOP) as f32;
    let data: Vec<f32> = (0..block_energy.len())
        .map(|i| {
            let e = block_energy[i] + block_energy.get(i + 1).copied().unwrap_or(block_energy[i]);
            (1e-7 + e * norm).ln()
        })
        .collect();
    progress.fraction(1.0);

    if let Some(f) = &cache_file {
        // A cache write failure is not worth failing the run for.
        let _ = std::fs::create_dir_all(f.parent().unwrap()).and_then(|_| {
            let tmp = f.with_extension("tmp");
            let mut w = std::fs::File::create(&tmp)?;
            w.write_all(&f32_to_bytes(&data))?;
            drop(w);
            std::fs::rename(&tmp, f)
        });
    }
    Ok(Envelope { data })
}

fn name(p: &Path) -> String {
    p.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
}

/// Stable FNV-1a over path, size, mtime, stream and envelope version.
fn cache_key(path: &Path, order: usize) -> Option<String> {
    let meta = std::fs::metadata(path).ok()?;
    let mtime = meta.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs();
    let abs = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let key = format!("{}|{}|{}|{}|{}", abs.display(), meta.len(), mtime, order, CACHE_VERSION);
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
