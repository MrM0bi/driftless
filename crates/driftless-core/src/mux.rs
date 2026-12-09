//! Render the donor track onto the target timeline and mux it into a copy of the target.
//!
//! ```text
//! ffmpeg #1: donor track -> container timeline -> exact speed change -> f32 PCM ──┐
//!                                                                                  │ stdout
//! driftless: place samples per plan segment (offset, 10 ms crossfades at steps)  <─┘
//!                                                                                  │ stdin
//! ffmpeg #2: target (all streams copied) + PCM -> FLAC/AAC/...  ──> .output.partial.mkv  <─┘
//! ```
//! A plan with speed 1, one segment and a non-negative offset can instead stream-copy the donor
//! packets with shifted timestamps (`Codec::Copy`).
//! The video is never decoded or re-encoded.

use crate::plan::{Codec, Plan, Speed};
use crate::probe::MediaInfo;
use crate::progress::Cancelled;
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

/// Temporary path the mux writes to before verification: a dotfile next to the output, so media
/// servers (Plex, Jellyfin) never scan a half-written or unverified file.
pub fn partial_path(output: &Path) -> PathBuf {
    let stem = output.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    output.with_file_name(format!(".{stem}.partial.mkv"))
}

fn drain_stderr(child: &mut Child) -> std::thread::JoinHandle<String> {
    let stderr = child.stderr.take().unwrap();
    std::thread::spawn(move || {
        let mut s = String::new();
        let _ = BufReader::new(stderr).read_to_string(&mut s);
        s
    })
}

fn default_layout(ch: usize) -> String {
    match ch {
        1 => "mono".into(),
        2 => "stereo".into(),
        6 => "5.1".into(),
        8 => "7.1".into(),
        n => format!("{n}c"),
    }
}

/// Target audio codecs Matroska cannot take by copy; they become FLAC (lossless).
const PCM_NEEDS_FLAC: &[&str] = &["pcm_dvd", "pcm_bluray"];

/// Arguments mapping and copying the target's streams (output stream order = target order, the
/// new track last): data streams and cover images dropped, `mov_text` to SRT, disc PCM to FLAC.
pub fn target_map_args(target: &MediaInfo) -> Vec<String> {
    let mut a: Vec<String> = vec!["-map".into(), "0".into(), "-map".into(), "-0:d".into()];
    for i in &target.attached_pics {
        a.extend(["-map".into(), format!("-0:{i}")]);
    }
    a.extend(["-c".into(), "copy".into()]);
    for s in &target.subtitles {
        if s.codec == "mov_text" {
            a.extend([format!("-c:s:{}", s.order), "srt".into()]);
        }
    }
    for t in &target.audio {
        if PCM_NEEDS_FLAC.contains(&t.codec.as_str()) {
            a.extend([format!("-c:a:{}", t.order), "flac".into()]);
        }
    }
    a
}

/// Metadata and disposition arguments for the new track at output audio index `n`.
fn track_args(plan: &Plan, target: &MediaInfo, n: usize) -> Vec<String> {
    let mut a = Vec::new();
    if let Some(l) = &plan.language {
        a.extend([format!("-metadata:s:a:{n}"), format!("language={l}")]);
    }
    if let Some(t) = &plan.title {
        a.extend([format!("-metadata:s:a:{n}"), format!("title={t}")]);
    }
    if plan.default {
        // Clear only the default flag on the originals; forced/comment flags stay.
        for t in &target.audio {
            a.extend([format!("-disposition:a:{}", t.order), "-default".into()]);
        }
        a.extend([format!("-disposition:a:{n}"), "default".into()]);
    } else {
        a.extend([format!("-disposition:a:{n}"), "0".into()]);
    }
    a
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
    if plan.codec == Codec::Copy {
        return render_copy(tools, plan, target, dest, progress);
    }
    let ds = donor.audio.get(plan.donor_track).context("donor track out of range")?;
    let ch = ds.channels.max(1) as usize;
    let layout = ds.channel_layout.clone().unwrap_or_else(|| default_layout(ch));
    let rate = plan.sample_rate;

    let mut chain = vec!["aresample=async=1:first_pts=0".to_string()];
    match stretch_filter(plan.speed, rate) {
        Some(f) => chain.push(f),
        None if rate != ds.sample_rate => chain.push(format!("aresample={rate}")),
        None => {}
    }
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

    let n = target.audio.len();
    let mut mux_cmd = tools.ffmpeg();
    mux_cmd
        .arg("-y")
        .arg("-i")
        .arg(&target.path)
        .args(["-f", "f32le", "-ar", &rate.to_string(), "-ch_layout", &layout, "-i", "pipe:0"])
        .args(target_map_args(target))
        .args(["-map", "1:a"])
        .args([format!("-c:a:{n}"), plan.codec.encoder().unwrap_or("flac").to_string()]);
    if let Some(b) = plan.bitrate.as_ref().filter(|_| plan.codec != Codec::Flac) {
        mux_cmd.args([format!("-b:a:{n}"), b.clone()]);
    }
    if matches!(plan.codec, Codec::Ac3 | Codec::Eac3) && ch > 6 {
        mux_cmd.args([format!("-ac:a:{n}"), "6".into()]);
    }
    mux_cmd.args(track_args(plan, target, n)).args(["-f", "matroska"]).arg(dest);
    let mut mux = mux_cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .context("failed to start ffmpeg (mux)")?;
    let mux_err = drain_stderr(&mut mux);

    // Original audio for the gaps: the target's reference track on the dub's layout and rate.
    let mut filler = if plan.fill {
        let mut c = tools
            .ffmpeg()
            .arg("-i")
            .arg(&target.path)
            .args(["-map", &format!("0:a:{}", plan.target_ref_track), "-vn", "-sn", "-dn"])
            .args(["-af", "aresample=async=1:first_pts=0"])
            .args(["-ac", &ch.to_string(), "-ar", &rate.to_string(), "-f", "f32le", "pipe:1"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .context("failed to start ffmpeg (fill decode)")?;
        let out = c.stdout.take();
        Some((c, out))
    } else {
        None
    };
    let routed = route(
        plan,
        rate,
        ch,
        target.duration,
        encoder_delay(plan.codec),
        dec.stdout.take().unwrap(),
        filler.as_mut().and_then(|f| f.1.take()),
        mux.stdin.take().unwrap(),
        progress,
    );
    if let Some((mut c, _)) = filler {
        let _ = c.kill();
        let _ = c.wait();
    }
    // Routing stops at the end of the target timeline; a donor with audio left gets cut off.
    let reached_eof = matches!(routed, Ok(true));
    if !reached_eof {
        let _ = dec.kill();
    }
    if routed.as_ref().is_err_and(|e| e.is::<Cancelled>()) {
        let _ = mux.kill();
    }
    let dec_status = dec.wait()?;
    let mux_status = mux.wait()?;
    let (dec_msg, mux_msg) = (dec_err.join().unwrap_or_default(), mux_err.join().unwrap_or_default());
    if let Err(e) = &routed {
        if e.is::<Cancelled>() {
            return Err(Cancelled.into());
        }
    }
    if !mux_status.success() {
        bail!("ffmpeg mux failed: {}", mux_msg.trim());
    }
    routed.with_context(|| format!("routing audio failed; ffmpeg said: {} {}", dec_msg.trim(), mux_msg.trim()))?;
    if reached_eof && !dec_status.success() {
        bail!("ffmpeg decode failed: {}", dec_msg.trim());
    }
    Ok(())
}

/// Stream-copy the donor track with its timestamps shifted by the (single, non-negative) offset.
fn render_copy(tools: &Tools, plan: &Plan, target: &MediaInfo, dest: &Path, progress: &dyn Progress) -> Result<()> {
    let offset = plan.segments.first().map(|s| s.offset).unwrap_or(0.0);
    let n = target.audio.len();
    let mut cmd = tools.ffmpeg();
    cmd.arg("-y")
        .arg("-i")
        .arg(&target.path)
        .args(["-itsoffset", &format!("{offset:.6}"), "-i"])
        .arg(&plan.donor)
        .args(target_map_args(target))
        .args(["-map", &format!("1:a:{}", plan.donor_track), "-t", &format!("{:.3}", target.duration)])
        .args(track_args(plan, target, n))
        .args(["-progress", "pipe:1", "-nostats", "-f", "matroska"])
        .arg(dest)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn().context("failed to start ffmpeg (mux)")?;
    let err = drain_stderr(&mut child);
    let total_us = target.duration * 1e6;
    let out = BufReader::new(child.stdout.take().unwrap());
    for line in std::io::BufRead::lines(out) {
        let line = line?;
        if let Some(v) = line.strip_prefix("out_time_us=") {
            if let Ok(us) = v.trim().parse::<f64>() {
                progress.fraction(us / total_us);
            }
        }
        if progress.cancelled() {
            let _ = child.kill();
            let _ = child.wait();
            return Err(Cancelled.into());
        }
    }
    let status = child.wait()?;
    if !status.success() {
        bail!("ffmpeg mux failed: {}", err.join().unwrap_or_default().trim());
    }
    progress.fraction(1.0);
    Ok(())
}

/// Priming samples an ffmpeg encoder puts in front of the audio that Matroska playback does not
/// remove (measured: an impulse muxed through each encoder comes back this much later). The router
/// starts that many frames early so the decoded track lands on time.
pub fn encoder_delay(codec: Codec) -> i64 {
    match codec {
        Codec::Aac => 1024,
        Codec::Ac3 | Codec::Eac3 => 256,
        Codec::Opus => 312,
        Codec::Flac | Codec::Copy => 0,
    }
}

/// Read stretched donor PCM, write target-timeline PCM starting `skip` frames in (encoder
/// priming compensation). Returns whether the donor stream was read to its end.
#[allow(clippy::too_many_arguments)]
fn route(
    plan: &Plan,
    rate: u32,
    ch: usize,
    duration: f64,
    skip: i64,
    src: impl Read,
    fill: Option<impl Read>,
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
    let mut fill = fill.map(|f| Source::new(f, ch, (KEEP_BACK * r) as i64));
    let gain = 10f32.powf(plan.fill_gain_db as f32 / 20.0);
    let gaps: Vec<(i64, i64)> =
        plan.gaps.iter().map(|g| ((g.start * r).round() as i64, (g.end * r).round() as i64)).collect();
    let mut out = BufWriter::with_capacity(1 << 20, dst);
    let mut frame = vec![0f32; ch];
    let mut a = vec![0f32; ch];
    let mut f = vec![0f32; ch];
    let mut seg = 0usize;
    let mut gi = 0usize;
    let mut bytes = Vec::with_capacity(ch * 4);
    for n in skip.min(total)..total {
        while seg + 1 < segs.len() && n >= segs[seg + 1].0 {
            seg += 1;
        }
        while gi < gaps.len() && n >= gaps[gi].1 {
            gi += 1;
        }
        let in_gap = gi < gaps.len() && n >= gaps[gi].0;
        // Near the end of a gap the dub fades in with the segment that starts there.
        let off = match segs.get(seg + 1) {
            Some(next) if in_gap && next.0 == gaps[gi].1 && 2 * n >= gaps[gi].0 + gaps[gi].1 => next.1,
            _ => segs[seg].1,
        };
        src.read_frame(n - off, &mut frame)?;
        // Crossfade from the previous segment over the first `xf` frames of a new one.
        let after_gap = gaps.iter().any(|g| g.1 == segs[seg].0);
        if seg > 0 && n - segs[seg].0 < xf && off == segs[seg].1 && !after_gap {
            src.read_frame(n - segs[seg - 1].1, &mut a)?;
            let w = (n - segs[seg].0) as f32 / xf as f32;
            for (f, x) in frame.iter_mut().zip(&a) {
                *f = *f * w + *x * (1.0 - w);
            }
        }
        if in_gap {
            let (gs, ge) = gaps[gi];
            // Weight of the gap content: ramps over `xf` at both edges (none at the file start).
            let w = (((n - gs) as f32 / xf as f32).min((ge - n) as f32 / xf as f32)).clamp(0.0, 1.0);
            let w = if gs <= skip { ((ge - n) as f32 / xf as f32).clamp(0.0, 1.0) } else { w };
            match fill.as_mut() {
                Some(fs) => fs.read_frame(n, &mut f)?,
                None => f.fill(0.0),
            }
            for (x, y) in frame.iter_mut().zip(&f) {
                *x = (*x * (1.0 - w) + y * gain * w).clamp(-1.0, 1.0);
            }
        }
        bytes.clear();
        for x in &frame {
            bytes.extend_from_slice(&x.to_le_bytes());
        }
        out.write_all(&bytes).context("writing to ffmpeg mux")?;
        if n % (rate as i64 * 30) == 0 {
            progress.fraction(n as f64 / total as f64);
            progress.check()?;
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
            // Reading far ahead (e.g. to a gap an hour in): drop what is already behind.
            let behind = (m - self.keep - self.base).min(self.frames());
            if behind > self.keep {
                self.buf.drain(..behind as usize * self.ch);
                self.base += behind;
            }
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
    fn fills_gaps_with_original_audio() {
        use crate::analyze::{Gap, GapKind};
        // Dub counts 0.000, 0.001, ...; original 0.5 + n/1000. Offset jumps +5 frames at 10:
        // frames 5..10 have no dub and take the original.
        let v = |base: f32| -> Vec<u8> { (0..100).flat_map(|i| (base + i as f32 / 1000.0).to_le_bytes()).collect() };
        let (src, orig) = (v(0.0), v(0.5));
        let plan = Plan {
            target: "t".into(),
            donor: "d".into(),
            donor_track: 0,
            target_ref_track: 0,
            speed: Speed::ONE,
            segments: vec![PlanSegment { start: 0.0, offset: 0.0 }, PlanSegment { start: 10.0, offset: 5.0 }],
            language: None,
            title: None,
            output: "o".into(),
            codec: Codec::Flac,
            codec_reason: String::new(),
            bitrate: None,
            sample_rate: 1,
            default: false,
            nudge: 0.0,
            gaps: vec![Gap { start: 5.0, end: 10.0, kind: GapKind::Cut, uncertainty: 0.0 }],
            fill: true,
            fill_gain_db: 0.0,
        };
        let mut out = Vec::new();
        route(&plan, 1, 1, 13.0, 0, &src[..], Some(&orig[..]), &mut out, &crate::progress::Silent).unwrap();
        let got: Vec<f32> = out.chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect();
        let want = [0.000, 0.001, 0.002, 0.003, 0.004, 0.005, 0.506, 0.507, 0.508, 0.509, 0.005, 0.006, 0.007];
        for (i, (g, w)) in got.iter().zip(want).enumerate() {
            assert!((g - w).abs() < 1e-6, "frame {i}: {g} != {w}");
        }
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
            codec: Codec::Flac,
            codec_reason: String::new(),
            bitrate: None,
            sample_rate: 1,
            default: false,
            nudge: 0.0,
            gaps: vec![],
            fill: false,
            fill_gain_db: 0.0,
        };
        let mut out = Vec::new();
        route(&plan, 1, 1, 14.0, 0, &src[..], None::<&[u8]>, &mut out, &crate::progress::Silent).unwrap();
        let v: Vec<f32> = out.chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect();
        assert_eq!(&v[..4], &[0.0, 0.0, 0.0, 1.0]);
        assert_eq!(v[9], 7.0);
        assert_eq!(v[10], 6.0 * 0.0 + 8.0); // first crossfade frame: all old segment (n-2 = 8)
        assert_eq!(v[13], 16.0);
    }
}
