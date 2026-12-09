//! Render the donor track onto the target timeline and mux it into a copy of the target.
//!
//! ```text
//! ffmpeg #1: donor track -> container timeline -> exact speed change -> f32 PCM ──┐
//!                                                                                  │ stdout
//! driftless: place samples per plan segment (offset, 10 ms crossfades at steps)  <─┘
//!                                                                                  │ stdin
//! ffmpeg #2: target (all streams copied) + PCM -> FLAC  ──> output.partial.mkv   <─┘
//! ```
//! The video is never decoded or re-encoded.

use crate::plan::{Plan, Speed};
use crate::probe::MediaInfo;
use crate::{Progress, Tools};
use anyhow::{Context, Result, bail};
use std::io::{BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};

/// Crossfade length at segment boundaries.
const CROSSFADE: f64 = 0.010;
/// How far back (seconds) a later segment may reach into already-read donor audio.
const KEEP_BACK: f64 = 120.0;

/// ffmpeg filter that changes the playback speed by `speed` without drifting.
///
/// Exact ratios `p/q` resample to a rate `B` divisible by `q`, relabel it as `B*p/q` and resample
/// back, so every rate is an integer and the ratio is exact (a 0.1 % change shifts pitch by
/// 0.1 %, inaudible; a PAL 4 % change restores the original pitch, which is what PAL speed-up
/// changed). Other factors fall back to `atempo` (pitch-preserving, float precision).
pub fn stretch_filter(speed: Speed, out_rate: u32) -> Option<String> {
    if speed.is_one() {
        return None;
    }
    Some(match speed.exact {
        Some(r) if r.den <= 48_000 && r.num <= 48_000 => {
            let q = r.den;
            let base = q * ((48_000 + q - 1) / q);
            format!("aresample={base},asetrate={},aresample={out_rate}", base * r.num / q)
        }
        _ => format!("atempo={:.9}", speed.factor),
    })
}

/// Default output path: `<target stem>.<lang>.mkv` next to the target.
pub fn default_output(target: &Path, language: Option<&str>) -> PathBuf {
    let stem = target.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "output".into());
    target.with_file_name(format!("{stem}.{}.mkv", language.unwrap_or("dub")))
}

/// Temporary path the mux writes to before verification.
pub fn partial_path(output: &Path) -> PathBuf {
    let stem = output.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    output.with_file_name(format!("{stem}.partial.mkv"))
}

fn drain_stderr(child: &mut Child) -> std::thread::JoinHandle<String> {
    let stderr = child.stderr.take().unwrap();
    std::thread::spawn(move || {
        let mut s = String::new();
        let _ = BufReader::new(stderr).read_to_string(&mut s);
        s
    })
}

/// Render `plan` into `dest` (Matroska). The caller verifies and renames.
pub fn render(
    tools: &Tools,
    plan: &Plan,
    target: &MediaInfo,
    donor: &MediaInfo,
    dest: &Path,
    progress: &dyn Progress,
) -> Result<()> {
    let ds = donor.audio.get(plan.donor_track).context("donor track out of range")?;
    let rate = ds.sample_rate;
    let ch = ds.channels.max(1) as usize;
    let layout = ds.channel_layout.clone().unwrap_or_else(|| match ch {
        1 => "mono".into(),
        2 => "stereo".into(),
        6 => "5.1".into(),
        8 => "7.1".into(),
        n => format!("{n}c"),
    });

    let mut chain = vec!["aresample=async=1:first_pts=0".to_string()];
    chain.extend(stretch_filter(plan.speed, rate));
    let mut dec = tools
        .ffmpeg()
        .arg("-i")
        .arg(&donor.path)
        .args(["-map", &format!("0:a:{}", plan.donor_track), "-vn", "-sn", "-dn"])
        .args(["-af", &chain.join(",")])
        .args(["-ac", &ch.to_string(), "-ar", &rate.to_string(), "-f", "f32le", "pipe:1"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("failed to start ffmpeg (decode)")?;
    let dec_err = drain_stderr(&mut dec);

    let new_idx = target.audio.len();
    let mut mux_cmd = tools.ffmpeg();
    mux_cmd
        .arg("-y")
        .arg("-i")
        .arg(&target.path)
        .args(["-f", "f32le", "-ar", &rate.to_string(), "-ch_layout", &layout, "-i", "pipe:0"])
        .args(["-map", "0", "-map", "-0:d", "-map", "1:a", "-c", "copy"])
        .args([&format!("-c:a:{new_idx}"), "flac"]);
    for s in &target.subtitles {
        if s.codec == "mov_text" {
            mux_cmd.args([&format!("-c:s:{}", s.order), "srt"]);
        }
    }
    if let Some(l) = &plan.language {
        mux_cmd.args([&format!("-metadata:s:a:{new_idx}"), &format!("language={l}")]);
    }
    if let Some(t) = &plan.title {
        mux_cmd.args([&format!("-metadata:s:a:{new_idx}"), &format!("title={t}")]);
    }
    mux_cmd.args([&format!("-disposition:a:{new_idx}"), "0", "-f", "matroska"]).arg(dest);
    let mut mux = mux_cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .context("failed to start ffmpeg (mux)")?;
    let mux_err = drain_stderr(&mut mux);

    let routed =
        route(plan, rate, ch, target.duration, dec.stdout.take().unwrap(), mux.stdin.take().unwrap(), progress);
    // Routing stops at the end of the target timeline; a donor with audio left gets cut off.
    let reached_eof = matches!(routed, Ok(true));
    if !reached_eof {
        let _ = dec.kill();
    }
    let dec_status = dec.wait()?;
    let mux_status = mux.wait()?;
    let (dec_msg, mux_msg) = (dec_err.join().unwrap_or_default(), mux_err.join().unwrap_or_default());
    if !mux_status.success() {
        bail!("ffmpeg mux failed: {}", mux_msg.trim());
    }
    routed.with_context(|| format!("routing audio failed; ffmpeg said: {} {}", dec_msg.trim(), mux_msg.trim()))?;
    if reached_eof && !dec_status.success() {
        bail!("ffmpeg decode failed: {}", dec_msg.trim());
    }
    Ok(())
}

/// Read stretched donor PCM, write target-timeline PCM. Returns whether the donor stream was
/// read to its end.
fn route(
    plan: &Plan,
    rate: u32,
    ch: usize,
    duration: f64,
    src: impl Read,
    dst: impl Write,
    progress: &dyn Progress,
) -> Result<bool> {
    let r = rate as f64;
    let total = (duration * r).ceil() as i64;
    // Segment boundaries and offsets in frames.
    let segs: Vec<(i64, i64)> =
        plan.segments.iter().map(|s| ((s.start * r).round() as i64, (s.offset * r).round() as i64)).collect();
    if segs.is_empty() {
        bail!("plan has no segments");
    }
    let xf = ((CROSSFADE * r) as i64).max(1);
    let mut src = Source::new(src, ch, (KEEP_BACK * r) as i64);
    let mut out = BufWriter::with_capacity(1 << 20, dst);
    let mut frame = vec![0f32; ch];
    let mut a = vec![0f32; ch];
    let mut seg = 0usize;
    let mut bytes = Vec::with_capacity(ch * 4);
    for n in 0..total {
        while seg + 1 < segs.len() && n >= segs[seg + 1].0 {
            seg += 1;
        }
        src.read_frame(n - segs[seg].1, &mut frame)?;
        // Crossfade from the previous segment over the first `xf` frames of a new one.
        if seg > 0 && n - segs[seg].0 < xf {
            src.read_frame(n - segs[seg - 1].1, &mut a)?;
            let w = (n - segs[seg].0) as f32 / xf as f32;
            for (f, x) in frame.iter_mut().zip(&a) {
                *f = *f * w + *x * (1.0 - w);
            }
        }
        bytes.clear();
        for x in &frame {
            bytes.extend_from_slice(&x.to_le_bytes());
        }
        out.write_all(&bytes).context("writing to ffmpeg mux")?;
        if n % (rate as i64 * 30) == 0 {
            progress.fraction(n as f64 / total as f64);
        }
    }
    out.flush()?;
    progress.fraction(1.0);
    Ok(src.eof)
}

/// Sequential PCM reader with a look-back window.
struct Source<R: Read> {
    r: BufReader<R>,
    ch: usize,
    keep: i64,
    base: i64,
    buf: Vec<f32>,
    eof: bool,
}

impl<R: Read> Source<R> {
    fn new(r: R, ch: usize, keep: i64) -> Self {
        Source { r: BufReader::with_capacity(1 << 20, r), ch, keep, base: 0, buf: Vec::new(), eof: false }
    }

    fn frames(&self) -> i64 {
        (self.buf.len() / self.ch) as i64
    }

    /// Frame `m` of the stretched donor, silence outside its range.
    fn read_frame(&mut self, m: i64, out: &mut [f32]) -> Result<()> {
        while !self.eof && m >= self.base + self.frames() {
            self.fill()?;
        }
        if m < self.base || m >= self.base + self.frames() {
            out.fill(0.0);
            return Ok(());
        }
        let i = (m - self.base) as usize * self.ch;
        out.copy_from_slice(&self.buf[i..i + self.ch]);
        // Drop audio far behind the read position.
        if m - self.base > 2 * self.keep {
            let drop = (m - self.base - self.keep) as usize;
            self.buf.drain(..drop * self.ch);
            self.base += drop as i64;
        }
        Ok(())
    }

    fn fill(&mut self) -> Result<()> {
        let mut bytes = vec![0u8; 1 << 16];
        let mut have = 0;
        // Read a whole number of samples.
        loop {
            let n = self.r.read(&mut bytes[have..])?;
            if n == 0 {
                self.eof = true;
                break;
            }
            have += n;
            if have % 4 == 0 {
                break;
            }
        }
        self.buf.extend(bytes[..have - have % 4].chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Rational;
    use crate::plan::PlanSegment;

    #[test]
    fn exact_stretch_filters() {
        let f = |n, d| stretch_filter(Speed::exact(Rational::new(n, d)), 44100).unwrap();
        assert_eq!(f(1001, 1000), "aresample=48000,asetrate=48048,aresample=44100");
        assert_eq!(f(1000, 1001), "aresample=48048,asetrate=48000,aresample=44100");
        assert_eq!(f(25, 24), "aresample=48000,asetrate=50000,aresample=44100");
        assert!(stretch_filter(Speed::ONE, 48000).is_none());
    }

    #[test]
    fn routes_segments_with_offsets() {
        // Mono source counting 0..100; offset +2 frames, then -3 frames from frame 10.
        let src: Vec<u8> = (0..100).flat_map(|i| (i as f32).to_le_bytes()).collect();
        let plan = Plan {
            target: "t".into(),
            donor: "d".into(),
            donor_track: 0,
            target_ref_track: 0,
            speed: Speed::ONE,
            segments: vec![PlanSegment { start: 0.0, offset: 2.0 }, PlanSegment { start: 10.0, offset: -3.0 }],
            language: None,
            title: None,
            output: "o".into(),
        };
        let mut out = Vec::new();
        route(&plan, 1, 1, 14.0, &src[..], &mut out, &crate::progress::Silent).unwrap();
        let v: Vec<f32> = out.chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect();
        assert_eq!(&v[..4], &[0.0, 0.0, 0.0, 1.0]);
        assert_eq!(v[9], 7.0);
        assert_eq!(v[10], 6.0 * 0.0 + 8.0); // first crossfade frame: all old segment (n-2 = 8)
        assert_eq!(v[13], 16.0);
    }
}
