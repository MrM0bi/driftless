//! Render the added tracks and assemble the output.
//!
//! Every added track is first written to a hidden sidecar file next to the output, on the target
//! timeline:
//! ```text
//! audio, re-encoded: ffmpeg (donor track -> exact speed change -> f32 PCM) -> router -> ffmpeg (encode) -> .mka
//!   (the router places samples per segment with 10 ms crossfades and fills gaps with the
//!    target's original audio from a third ffmpeg)
//! audio, copied:     ffmpeg -itsoffset <offset> (donor packets untouched)                       -> .mka
//! subtitles:         ffmpeg -copyts, timestamps mapped piecewise with the setts filter          -> .mks
//! ```
//! Then ffmpeg or mkvmerge copies the kept target streams plus the sidecars into the output. The
//! video is never decoded or re-encoded; sidecars are removed afterwards in every case.

use crate::plan::{Codec, DonorPlan, Kind, Muxer, NewAudio, Plan, Source as Src, Speed, TrackId};
use crate::probe::{AudioStream, MediaInfo};
use crate::progress::Cancelled;
use crate::{Progress, Tools};
use anyhow::{Context, Result, bail};
use serde::Serialize;
use std::io::{BufRead, BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

/// Crossfade length at segment boundaries.
const CROSSFADE: f64 = 0.010;
/// Fade into and out of a gap filled with the original audio.
const GAP_FADE: f64 = 0.040;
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

/// Default output path: `<target stem>.<lang>[.<lang>...].mkv` next to the target.
pub fn default_output(target: &Path, languages: &[&str]) -> PathBuf {
    let stem = target.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "output".into());
    let tag = if languages.is_empty() { "dub".to_string() } else { languages.join(".") };
    target.with_file_name(format!("{stem}.{tag}.mkv"))
}

/// Temporary path the mux writes to before verification: a dotfile next to the output, so media
/// servers (Plex, Jellyfin) never scan a half-written or unverified file.
pub fn partial_path(output: &Path) -> PathBuf {
    let stem = output.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    output.with_file_name(format!(".{stem}.partial.mkv"))
}

/// Hidden sidecar for one added track, next to the output.
fn sidecar_path(output: &Path, donor: usize, kind: char, track: usize) -> PathBuf {
    let stem = output.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let ext = if kind == 'a' { "mka" } else { "mks" };
    output.with_file_name(format!(".{stem}.partial.d{donor}{kind}{track}.{ext}"))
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

/// Removes the sidecars when dropped (success, error or cancel).
struct Sidecars(Vec<PathBuf>);

impl Drop for Sidecars {
    fn drop(&mut self) {
        for p in &self.0 {
            let _ = std::fs::remove_file(p);
        }
    }
}

/// One rendered track ready for assembly.
struct Side {
    path: PathBuf,
    id: TrackId,
    sub: bool,
    language: Option<String>,
    title: Option<String>,
    default: bool,
    forced: bool,
}

/// Render every added track and assemble `plan` into `dest` (Matroska). The caller verifies and
/// renames. `donors[i]` is the probe of `plan.donors[i]`.
pub fn render(
    tools: &Tools,
    plan: &Plan,
    target: &MediaInfo,
    donors: &[MediaInfo],
    dest: &Path,
    progress: &dyn Progress,
) -> Result<MuxReport> {
    let mut guard = Sidecars(vec![]);
    let mut sides = Vec::new();
    for (i, (dp, donor)) in plan.donors.iter().zip(donors).enumerate() {
        for a in &dp.audio {
            let path = sidecar_path(&plan.output, i, 'a', a.track);
            guard.0.push(path.clone());
            progress.stage(&format!(
                "rendering {} audio #{} ({}, {})",
                donor.name(),
                a.track,
                a.language.as_deref().unwrap_or("und"),
                codec_name(a.codec)
            ));
            if a.codec == Codec::Copy {
                render_copy(tools, dp, a, donor, target.duration, &path, progress)?;
            } else {
                render_audio(tools, dp, a, target, donor, &path, progress)?;
            }
            sides.push(Side {
                path,
                id: TrackId::new(Src::Donor(i), Kind::Audio, a.track),
                sub: false,
                language: a.language.clone(),
                title: a.title.clone(),
                default: a.default,
                forced: false,
            });
        }
    }
    for (i, (dp, donor)) in plan.donors.iter().zip(donors).enumerate() {
        for s in &dp.subs {
            let path = sidecar_path(&plan.output, i, 's', s.track);
            guard.0.push(path.clone());
            progress.stage(&format!("retiming {} subtitles #{}", donor.name(), s.track));
            render_sub(tools, dp, s.track, &s.codec, donor, &path)?;
            sides.push(Side {
                path,
                id: TrackId::new(Src::Donor(i), Kind::Subtitle, s.track),
                sub: true,
                language: s.language.clone(),
                title: s.title.clone(),
                default: false,
                forced: s.forced,
            });
        }
    }
    progress.stage(&format!("muxing with {}", if plan.muxer == Muxer::Mkvmerge { "mkvmerge" } else { "ffmpeg" }));
    match plan.muxer {
        Muxer::Ffmpeg => assemble_ffmpeg_fixing(tools, plan, target, &sides, dest, progress),
        Muxer::Mkvmerge => assemble_mkvmerge(tools, plan, target, &sides, dest, progress),
    }
}

/// What the muxer warned about, and what driftless did about it.
#[derive(Clone, Debug, Default, Serialize)]
pub struct MuxReport {
    pub warnings: Vec<String>,
    pub fixes: Vec<String>,
}

/// Extra ffmpeg flags chosen after a warning.
#[derive(Clone, Copy, Default)]
struct Retry {
    strict_interleave: bool,
    big_queue: bool,
}

/// Warnings ffmpeg prints that driftless knows how to fix by muxing again.
const FORCED_INTERLEAVE: &str = "Delay between the first packet and last packet in the muxing queue";
const QUEUE_FULL: &str = "Too many packets buffered for output stream";

/// Assemble with ffmpeg; on a known warning or error, mux again with its fix (once per fix).
fn assemble_ffmpeg_fixing(
    tools: &Tools,
    plan: &Plan,
    target: &MediaInfo,
    sides: &[Side],
    dest: &Path,
    progress: &dyn Progress,
) -> Result<MuxReport> {
    let mut retry = Retry { strict_interleave: plan.tweaks.strict_interleave, big_queue: false };
    let mut report = MuxReport::default();
    loop {
        match assemble_ffmpeg(tools, plan, target, sides, dest, progress, retry) {
            Err(e) if format!("{e:#}").contains(QUEUE_FULL) && !retry.big_queue => {
                report
                    .fixes
                    .push("ffmpeg's muxing queue overflowed; muxed again with -max_muxing_queue_size 9999".into());
                progress.info("muxing queue overflowed: muxing again with a larger queue");
                retry.big_queue = true;
            }
            Err(e) => return Err(e),
            Ok(stderr) => {
                let warnings = warning_lines(&stderr);
                if warnings.iter().any(|w| w.contains(FORCED_INTERLEAVE)) && !retry.strict_interleave {
                    report.warnings.extend(warnings);
                    report.fixes.push(
                        "ffmpeg forced the interleaving (a stream lagged more than 10 s); muxed again with \
                         -max_interleave_delta 0"
                            .into(),
                    );
                    progress.info("ffmpeg forced the interleaving: muxing again with -max_interleave_delta 0");
                    retry.strict_interleave = true;
                    continue;
                }
                for w in &warnings {
                    progress.info(&format!("ffmpeg: {w}"));
                }
                report.warnings.extend(warnings);
                return Ok(report);
            }
        }
    }
}

/// Distinct, meaningful warning lines from ffmpeg's stderr (at most 20).
fn warning_lines(stderr: &str) -> Vec<String> {
    let mut v: Vec<String> = Vec::new();
    for l in stderr.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with("Last message repeated")) {
        // "[matroska @ 0x55d...] message" -> "matroska: message"
        let clean = match l.strip_prefix('[').and_then(|r| r.split_once(']')) {
            Some((who, msg)) => format!("{}: {}", who.split(" @ ").next().unwrap_or(who), msg.trim()),
            None => l.to_string(),
        };
        if !v.contains(&clean) {
            v.push(clean);
        }
        if v.len() >= 20 {
            break;
        }
    }
    v
}

fn codec_name(c: Codec) -> &'static str {
    match c {
        Codec::Copy => "copy",
        Codec::Flac => "flac",
        Codec::Aac => "aac",
        Codec::Ac3 => "ac3",
        Codec::Eac3 => "eac3",
        Codec::Opus => "opus",
    }
}

/// Run an ffmpeg that writes `-progress pipe:1`, reporting fractions of `total` seconds.
/// Returns ffmpeg's stderr (warnings, when the log level lets them through).
fn run_ffmpeg_progress(mut cmd: Command, total: f64, what: &str, progress: &dyn Progress) -> Result<String> {
    cmd.args(["-progress", "pipe:1", "-nostats"]).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = cmd.spawn().with_context(|| format!("failed to start ffmpeg ({what})"))?;
    let err = drain_stderr(&mut child);
    let out = BufReader::new(child.stdout.take().unwrap());
    for line in out.lines() {
        let line = line?;
        if let Some(v) = line.strip_prefix("out_time_us=") {
            if let Ok(us) = v.trim().parse::<f64>() {
                progress.fraction((us / 1e6 / total.max(1.0)).clamp(0.0, 1.0));
            }
        }
        if progress.cancelled() {
            let _ = child.kill();
            let _ = child.wait();
            return Err(Cancelled.into());
        }
    }
    let status = child.wait()?;
    let err = err.join().unwrap_or_default();
    if !status.success() {
        bail!("ffmpeg {what} failed: {}", err.trim());
    }
    progress.fraction(1.0);
    Ok(err)
}

/// Stream-copy a donor audio track shifted by the (single, non-negative) offset.
fn render_copy(
    tools: &Tools,
    dp: &DonorPlan,
    a: &NewAudio,
    donor: &MediaInfo,
    duration: f64,
    dest: &Path,
    progress: &dyn Progress,
) -> Result<()> {
    let offset = dp.segments.first().map(|s| s.offset).unwrap_or(0.0);
    let mut cmd = tools.ffmpeg();
    cmd.arg("-y")
        .args(["-itsoffset", &format!("{offset:.6}"), "-i"])
        .arg(&donor.path)
        .args(["-map", &format!("0:a:{}", a.track), "-c", "copy", "-t", &format!("{duration:.3}")])
        .args(["-f", "matroska"])
        .arg(dest);
    run_ffmpeg_progress(cmd, duration, "copy", progress).map(|_| ())
}

/// `setts` expression mapping donor timestamps onto the target timeline, piecewise per segment.
pub fn retime_expr(dp: &DonorPlan) -> String {
    let runs = dp.donor_runs();
    let piece = |scale: f64, off: f64| format!("TS*{scale:.12}+{off:.6}/TB");
    let mut e = runs.first().map_or_else(|| piece(1.0 / dp.speed.factor, 0.0), |r| piece(r.1, r.2));
    for (d, scale, off) in runs.iter().skip(1) {
        e = format!("if(gte(TS*TB\\,{d:.6})\\,{}\\,{e})", piece(*scale, *off));
    }
    format!("setts=ts=max(0\\,{e})")
}

/// Copy (or convert to SRT) a donor subtitle track with retimed timestamps.
fn render_sub(tools: &Tools, dp: &DonorPlan, track: usize, codec: &str, donor: &MediaInfo, dest: &Path) -> Result<()> {
    let mut cmd = tools.ffmpeg();
    cmd.arg("-y")
        .arg("-copyts")
        .arg("-i")
        .arg(&donor.path)
        .args(["-map", &format!("0:s:{track}")])
        .args(["-c:s", if codec == "mov_text" { "srt" } else { "copy" }])
        .args(["-bsf:s", &retime_expr(dp)])
        .args(["-f", "matroska"])
        .arg(dest);
    crate::tools::run_capture(&mut cmd).map(|_| ())
}

/// Decode, stretch and route one donor audio track, encode it into a sidecar.
fn render_audio(
    tools: &Tools,
    dp: &DonorPlan,
    a: &NewAudio,
    target: &MediaInfo,
    donor: &MediaInfo,
    dest: &Path,
    progress: &dyn Progress,
) -> Result<()> {
    let ds = donor.audio.get(a.track).context("donor track out of range")?;
    let ch = ds.channels.max(1) as usize;
    let layout = ds.channel_layout.clone().unwrap_or_else(|| default_layout(ch));
    let rate = a.sample_rate;
    let mut dec = decoder(tools, donor, a.track, dp.speed, rate, ch, None)?;
    let dec_err = drain_stderr(&mut dec);

    let mut enc_cmd = tools.ffmpeg();
    enc_cmd
        .arg("-y")
        .args(["-f", "f32le", "-ar", &rate.to_string(), "-ch_layout", &layout, "-i", "pipe:0"])
        .args(["-c:a", a.codec.encoder().unwrap_or("flac")]);
    if let Some(b) = a.bitrate.as_ref().filter(|_| a.codec != Codec::Flac) {
        enc_cmd.args(["-b:a", b]);
    }
    if a.codec == Codec::Flac {
        // From f32 the encoder would pick 24 bit; a lossy donor needs only 16 (2.5 times smaller).
        enc_cmd.args(if a.bits > 16 { ["-sample_fmt", "s32"] } else { ["-sample_fmt", "s16"] });
    }
    if matches!(a.codec, Codec::Ac3 | Codec::Eac3) && ch > 6 {
        enc_cmd.args(["-ac", "6"]);
    }
    enc_cmd.args(["-f", "matroska"]).arg(dest);
    let mut enc = enc_cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .context("failed to start ffmpeg (encode)")?;
    let enc_err = drain_stderr(&mut enc);

    // Original audio for the gaps: the target's reference track on the dub's layout and rate.
    let mut filler =
        if dp.fill { Some(ref_decoder(tools, target, dp.target_ref_track, rate, ch, None)?) } else { None };
    let total = (target.duration * rate as f64).ceil() as i64;
    // No early start for the encoder's priming: the encoder signals it (first block before 0),
    // and players drop it (ffmpeg 9 does; driftless trims it where the local ffmpeg does not).
    let window = Window { start: 0, end: total, src_base: 0, fill_base: 0 };
    let routed = route(
        dp,
        rate,
        ch,
        window,
        dec.stdout.take().unwrap(),
        filler.as_mut().and_then(|f| f.stdout.take()),
        enc.stdin.take().unwrap(),
        progress,
    );
    if let Some(mut c) = filler {
        let _ = c.kill();
        let _ = c.wait();
    }
    // Routing stops at the end of the target timeline; a donor with audio left gets cut off.
    let reached_eof = matches!(routed, Ok(true));
    if !reached_eof {
        let _ = dec.kill();
    }
    if routed.as_ref().is_err_and(|e| e.is::<Cancelled>()) {
        let _ = enc.kill();
    }
    let dec_status = dec.wait()?;
    let enc_status = enc.wait()?;
    let (dec_msg, enc_msg) = (dec_err.join().unwrap_or_default(), enc_err.join().unwrap_or_default());
    if let Err(e) = &routed {
        if e.is::<Cancelled>() {
            return Err(Cancelled.into());
        }
    }
    if !enc_status.success() {
        bail!("ffmpeg encode failed: {}", enc_msg.trim());
    }
    routed.with_context(|| format!("routing audio failed; ffmpeg said: {} {}", dec_msg.trim(), enc_msg.trim()))?;
    if reached_eof && !dec_status.success() {
        bail!("ffmpeg decode failed: {}", dec_msg.trim());
    }
    Ok(())
}

/// The decode's first filter; the priming trim applies from the start of the file only (a seek
/// lands on timestamps, past it).
fn lead(a: &AudioStream, seek: Option<f64>) -> String {
    crate::decode::lead_filter(if seek.is_some() { 0 } else { a.priming })
}

/// ffmpeg decoding a donor audio track to stretched f32 PCM on stdout, optionally from donor
/// time `seek` on (approximate to the sample; for previews).
#[allow(clippy::too_many_arguments)]
pub fn decoder(
    tools: &Tools,
    media: &MediaInfo,
    track: usize,
    speed: Speed,
    rate: u32,
    ch: usize,
    seek: Option<f64>,
) -> Result<Child> {
    let a = media.audio.get(track).context("donor track out of range")?;
    let (path, in_rate) = (&media.path, a.sample_rate);
    let mut chain = vec![lead(a, seek)];
    match stretch_filter(speed, rate) {
        Some(f) => chain.push(f),
        None if rate != in_rate => chain.push(format!("aresample={rate}")),
        None => {}
    }
    let mut cmd = tools.ffmpeg();
    if let Some(t) = seek {
        cmd.args(["-ss", &format!("{:.6}", t.max(0.0))]);
    }
    cmd.arg("-i")
        .arg(path)
        .args(["-map", &format!("0:a:{track}"), "-vn", "-sn", "-dn"])
        .args(["-af", &chain.join(",")])
        .args(["-ac", &ch.to_string(), "-ar", &rate.to_string(), "-f", "f32le", "pipe:1"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("failed to start ffmpeg (decode)")
}

/// ffmpeg decoding a target audio track to f32 PCM on stdout (gap fill, previews).
pub fn ref_decoder(
    tools: &Tools,
    target: &MediaInfo,
    track: usize,
    rate: u32,
    ch: usize,
    seek: Option<f64>,
) -> Result<Child> {
    let mut cmd = tools.ffmpeg();
    if let Some(t) = seek {
        cmd.args(["-ss", &format!("{:.6}", t.max(0.0))]);
    }
    cmd.arg("-i")
        .arg(&target.path)
        .args(["-map", &format!("0:a:{track}"), "-vn", "-sn", "-dn"])
        .args(["-af", &lead(target.audio.get(track).context("target track out of range")?, seek)])
        .args(["-ac", &ch.to_string(), "-ar", &rate.to_string(), "-f", "f32le", "pipe:1"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .context("failed to start ffmpeg (reference decode)")
}

/// Output dispositions: per output audio track (in output order) the track and whether it gets
/// the default flag; empty when the target's flags are kept.
fn audio_default_flags(plan: &Plan) -> Vec<(TrackId, bool)> {
    let Some(d) = plan.default_audio else { return vec![] };
    plan.order(Kind::Audio).into_iter().map(|t| (t, t == d)).collect()
}

fn assemble_ffmpeg(
    tools: &Tools,
    plan: &Plan,
    target: &MediaInfo,
    sides: &[Side],
    dest: &Path,
    progress: &dyn Progress,
    retry: Retry,
) -> Result<String> {
    let mut cmd = tools.ffmpeg();
    // Let warnings through (the shared flags say "error"; the last -loglevel wins).
    cmd.args(["-loglevel", "warning"]);
    // -copyts: every input keeps its timestamps (the sidecars are already on the target timeline).
    cmd.arg("-y").arg("-copyts").arg("-i").arg(&target.path);
    for s in sides {
        cmd.arg("-i").arg(&s.path);
    }
    cmd.args(["-map", "0:V?"]);
    // Map order is output order.
    for t in plan.order(Kind::Audio).into_iter().chain(plan.order(Kind::Subtitle)) {
        let c = if t.kind == Kind::Audio { 'a' } else { 's' };
        let map = match t.source {
            Src::Target => format!("0:{c}:{}", t.order),
            Src::Donor(_) => {
                let k = sides.iter().position(|s| s.id == t).context("added track without a sidecar")?;
                format!("{}:{c}:0", k + 1)
            }
        };
        cmd.args(["-map".to_string(), map]);
    }
    if !plan.tweaks.drop_attachments {
        cmd.args(["-map", "0:t?"]);
    }
    cmd.args(["-c", "copy"]);
    if plan.tweaks.drop_chapters {
        cmd.args(["-map_chapters", "-1"]);
    }
    let out_index = |t: TrackId| plan.output_index(t).context("track missing from the output order");
    for r in &plan.target_renames {
        let Some(n) = plan.output_index(TrackId::new(Src::Target, r.kind, r.order)) else { continue };
        let spec = format!("{}:{n}", if r.kind == Kind::Audio { 'a' } else { 's' });
        if let Some(l) = &r.language {
            cmd.args([format!("-metadata:s:{spec}"), format!("language={l}")]);
        }
        if let Some(t) = &r.title {
            cmd.args([format!("-metadata:s:{spec}"), format!("title={t}")]);
        }
    }
    for &t in &plan.target_subs {
        if target.subtitles[t].codec == "mov_text" {
            let n = out_index(TrackId::new(Src::Target, Kind::Subtitle, t))?;
            cmd.args([format!("-c:s:{n}"), "srt".into()]);
        }
    }
    for &t in &plan.target_audio {
        if PCM_NEEDS_FLAC.contains(&target.audio[t].codec.as_str()) {
            let n = out_index(TrackId::new(Src::Target, Kind::Audio, t))?;
            cmd.args([format!("-c:a:{n}"), "flac".into()]);
        }
    }
    for s in sides {
        let spec = format!("{}:{}", if s.sub { 's' } else { 'a' }, out_index(s.id)?);
        if let Some(l) = &s.language {
            cmd.args([format!("-metadata:s:{spec}"), format!("language={l}")]);
        }
        if let Some(t) = &s.title {
            cmd.args([format!("-metadata:s:{spec}"), format!("title={t}")]);
        }
        let disp = match (s.default, s.forced) {
            (true, _) => "default",
            (false, true) => "forced",
            _ => "0",
        };
        cmd.args([format!("-disposition:{spec}"), disp.into()]);
    }
    for (n, (t, default)) in audio_default_flags(plan).into_iter().enumerate() {
        if t.source == Src::Target {
            // Clear or set only the default flag on the originals; forced/comment flags stay.
            cmd.args([format!("-disposition:a:{n}"), if default { "+default" } else { "-default" }.into()]);
        }
    }
    if retry.strict_interleave {
        cmd.args(["-max_interleave_delta", "0"]);
    }
    if retry.big_queue {
        cmd.args(["-max_muxing_queue_size", "9999"]);
    }
    cmd.args(["-f", "matroska"]).arg(dest);
    run_ffmpeg_progress(cmd, target.duration, "mux", progress)
}

/// mkvmerge track ids of the target by type (`video`, `audio`, `subtitles`), in file order.
fn mkvmerge_ids(mkvmerge: &Path, target: &Path) -> Result<(Vec<u64>, Vec<u64>, Vec<u64>)> {
    let mut cmd = crate::tools::command(mkvmerge);
    cmd.arg("-J").arg(target);
    let out = crate::tools::run_capture(&mut cmd)?;
    let v: serde_json::Value = serde_json::from_slice(&out).context("mkvmerge -J returned invalid JSON")?;
    let (mut vid, mut a, mut s) = (vec![], vec![], vec![]);
    for t in v.get("tracks").and_then(|t| t.as_array()).into_iter().flatten() {
        let id = t.get("id").and_then(|x| x.as_u64()).unwrap_or(0);
        match t.get("type").and_then(|x| x.as_str()) {
            Some("video") => vid.push(id),
            Some("audio") => a.push(id),
            Some("subtitles") => s.push(id),
            _ => {}
        }
    }
    Ok((vid, a, s))
}

fn assemble_mkvmerge(
    tools: &Tools,
    plan: &Plan,
    target: &MediaInfo,
    sides: &[Side],
    dest: &Path,
    progress: &dyn Progress,
) -> Result<MuxReport> {
    let mkvmerge = tools.mkvmerge.as_ref().context("mkvmerge not found")?;
    let (vids, aids, sids) = mkvmerge_ids(mkvmerge, &target.path)?;
    if aids.len() != target.audio.len() || sids.len() != target.subtitles.len() {
        bail!(
            "mkvmerge and ffprobe disagree on the target's tracks ({} vs {} audio, {} vs {} subtitles); use --muxer ffmpeg",
            aids.len(),
            target.audio.len(),
            sids.len(),
            target.subtitles.len()
        );
    }
    let ids = |all: &[u64], keep: &[usize]| keep.iter().map(|&k| all[k].to_string()).collect::<Vec<_>>().join(",");
    let mut cmd = crate::tools::command(mkvmerge);
    cmd.arg("--gui-mode").arg("-o").arg(dest);
    if plan.target_audio.is_empty() {
        cmd.arg("--no-audio");
    } else {
        cmd.args(["--audio-tracks", &ids(&aids, &plan.target_audio)]);
    }
    if plan.target_subs.is_empty() {
        cmd.arg("--no-subtitles");
    } else {
        cmd.args(["--subtitle-tracks", &ids(&sids, &plan.target_subs)]);
    }
    for (t, default) in audio_default_flags(plan) {
        if t.source == Src::Target {
            cmd.args(["--default-track-flag", &format!("{}:{}", aids[t.order], u8::from(default))]);
        }
    }
    if plan.reordered() {
        // FILE:TRACK pairs; the target is file 0, sidecar k file k + 1. Video first, as by default.
        let mut order: Vec<String> = vids.iter().map(|v| format!("0:{v}")).collect();
        for t in plan.order(Kind::Audio).into_iter().chain(plan.order(Kind::Subtitle)) {
            order.push(match t.source {
                Src::Target => format!("0:{}", if t.kind == Kind::Audio { aids[t.order] } else { sids[t.order] }),
                Src::Donor(_) => {
                    let k = sides.iter().position(|s| s.id == t).context("added track without a sidecar")?;
                    format!("{}:0", k + 1)
                }
            });
        }
        cmd.args(["--track-order", &order.join(",")]);
    }
    if plan.tweaks.drop_chapters {
        cmd.arg("--no-chapters");
    }
    if plan.tweaks.drop_attachments {
        cmd.arg("--no-attachments");
    }
    for r in &plan.target_renames {
        let ids = if r.kind == crate::plan::Kind::Audio { &aids } else { &sids };
        let Some(id) = ids.get(r.order) else { continue };
        if let Some(l) = &r.language {
            cmd.args(["--language", &format!("{id}:{l}")]);
        }
        if let Some(t) = &r.title {
            cmd.args(["--track-name", &format!("{id}:{t}")]);
        }
    }
    cmd.arg(&target.path);
    for s in sides {
        if let Some(l) = &s.language {
            cmd.args(["--language", &format!("0:{l}")]);
        }
        if let Some(t) = &s.title {
            cmd.args(["--track-name", &format!("0:{t}")]);
        }
        cmd.args(["--default-track-flag", &format!("0:{}", u8::from(s.default))]);
        if s.forced {
            cmd.args(["--forced-display-flag", "0:1"]);
        }
        cmd.arg(&s.path);
    }
    cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = cmd.spawn().context("failed to start mkvmerge")?;
    let err = drain_stderr(&mut child);
    let mut msgs = Vec::new();
    for line in BufReader::new(child.stdout.take().unwrap()).lines() {
        let line = line?;
        if let Some(p) = line.strip_prefix("#GUI#progress ") {
            if let Ok(p) = p.trim().trim_end_matches('%').parse::<f64>() {
                progress.fraction(p / 100.0);
            }
        } else if line.starts_with("#GUI#error") || line.starts_with("#GUI#warning") {
            msgs.push(line);
        }
        if progress.cancelled() {
            let _ = child.kill();
            let _ = child.wait();
            return Err(Cancelled.into());
        }
    }
    let status = child.wait()?;
    // mkvmerge: 0 ok, 1 warnings (output written), 2 error.
    if status.code().is_none_or(|c| c >= 2) {
        bail!("mkvmerge failed: {} {}", msgs.join("; "), err.join().unwrap_or_default().trim());
    }
    let mut report = MuxReport::default();
    for m in msgs.iter().filter(|m| m.starts_with("#GUI#warning")) {
        let w = format!("mkvmerge: {}", m.trim_start_matches("#GUI#warning ").trim());
        progress.info(&w);
        if !report.warnings.contains(&w) {
            report.warnings.push(w);
        }
    }
    progress.fraction(1.0);
    Ok(report)
}

/// Target frames to produce, and where the PCM sources start.
#[derive(Clone, Copy, Debug)]
pub struct Window {
    /// First target frame written (0 for a full render).
    pub start: i64,
    /// One past the last target frame.
    pub end: i64,
    /// Stretched-donor frame index of the first frame the donor source delivers.
    pub src_base: i64,
    /// Target frame index of the first frame the fill source delivers.
    pub fill_base: i64,
}

/// Read stretched donor PCM, write target-timeline PCM for `w`. Returns whether the donor stream
/// was read to its end.
#[allow(clippy::too_many_arguments)]
pub fn route(
    dp: &DonorPlan,
    rate: u32,
    ch: usize,
    w: Window,
    src: impl Read,
    fill: Option<impl Read>,
    dst: impl Write,
    progress: &dyn Progress,
) -> Result<bool> {
    let r = rate as f64;
    // Segment boundaries in frames; a constant offset as whole frames (sample-exact copies), a
    // drifting one as a line in frames.
    let segs: Vec<(i64, i64)> =
        dp.segments.iter().map(|s| ((s.start * r).round() as i64, (s.offset * r).round() as i64)).collect();
    if segs.is_empty() {
        bail!("plan has no segments");
    }
    let lines: Vec<(f64, f64, f64)> = dp.segments.iter().map(|s| (s.start * r, s.offset * r, s.drift)).collect();
    // Source position of output frame n in segment k: whole frames, or fractional with drift.
    let pos = |k: usize, n: i64| -> Pos {
        let (s0, o, d) = lines[k];
        if d == 0.0 { Pos::Whole(n - segs[k].1) } else { Pos::Frac(n as f64 - (o + d * (n as f64 - s0))) }
    };
    let xf = ((CROSSFADE * r) as i64).max(1);
    let mut src = Source::new(src, ch, (KEEP_BACK * r) as i64, w.src_base);
    let mut fill = fill.map(|f| Source::new(f, ch, (KEEP_BACK * r) as i64, w.fill_base));
    // Per gap: frames and the gain matching the original audio to the dub around it.
    let gaps: Vec<(i64, i64)> =
        dp.gaps.iter().map(|g| ((g.start * r).round() as i64, (g.end * r).round() as i64)).collect();
    let gains: Vec<f32> =
        dp.gaps.iter().map(|g| 10f32.powf(g.gain_db.unwrap_or(dp.fill_gain_db) as f32 / 20.0)).collect();
    // Fades into and out of a gap: longer than a splice crossfade, so the change of voice and
    // room is less abrupt.
    let gf = ((GAP_FADE * r) as i64).max(1);
    let mut out = BufWriter::with_capacity(1 << 20, dst);
    let mut frame = vec![0f32; ch];
    let mut a = vec![0f32; ch];
    let mut f = vec![0f32; ch];
    let mut seg = 0usize;
    let mut gi = 0usize;
    let mut bytes = Vec::with_capacity(ch * 4);
    let total = (w.end - w.start).max(1);
    for n in w.start..w.end {
        while seg + 1 < segs.len() && n >= segs[seg + 1].0 {
            seg += 1;
        }
        while gi < gaps.len() && n >= gaps[gi].1 {
            gi += 1;
        }
        let in_gap = gi < gaps.len() && n >= gaps[gi].0;
        // Near the end of a gap the dub fades in with the segment that starts there.
        let k = match segs.get(seg + 1) {
            Some(next) if in_gap && next.0 == gaps[gi].1 && 2 * n >= gaps[gi].0 + gaps[gi].1 => seg + 1,
            _ => seg,
        };
        src.read(pos(k, n), &mut frame)?;
        // Crossfade from the previous segment over the first `xf` frames of a new one.
        let after_gap = gaps.iter().any(|g| g.1 == segs[seg].0);
        if seg > 0 && n - segs[seg].0 < xf && k == seg && !after_gap {
            src.read(pos(seg - 1, n), &mut a)?;
            let wt = (n - segs[seg].0) as f32 / xf as f32;
            for (f, x) in frame.iter_mut().zip(&a) {
                *f = *f * wt + *x * (1.0 - wt);
            }
        }
        if in_gap {
            let (gs, ge) = gaps[gi];
            // Weight of the gap content: ramps over `xf` at both edges (none at the file start).
            let wt = (((n - gs) as f32 / gf as f32).min((ge - n) as f32 / gf as f32)).clamp(0.0, 1.0);
            let wt = if gs <= 0 { ((ge - n) as f32 / gf as f32).clamp(0.0, 1.0) } else { wt };
            let gain = gains[gi];
            match fill.as_mut() {
                Some(fs) => fs.read_frame(n, &mut f)?,
                None => f.fill(0.0),
            }
            for (x, y) in frame.iter_mut().zip(&f) {
                *x = (*x * (1.0 - wt) + y * gain * wt).clamp(-1.0, 1.0);
            }
        }
        bytes.clear();
        for x in &frame {
            bytes.extend_from_slice(&x.to_le_bytes());
        }
        out.write_all(&bytes).context("writing PCM to ffmpeg")?;
        if (n - w.start) % (rate as i64 * 30) == 0 {
            progress.fraction((n - w.start) as f64 / total as f64);
            progress.check()?;
        }
    }
    out.flush()?;
    progress.fraction(1.0);
    Ok(src.eof)
}

/// A source position: a whole frame, or between frames (drifting segments).
#[derive(Clone, Copy, Debug)]
enum Pos {
    Whole(i64),
    Frac(f64),
}

/// Taps and phases of the fractional-delay filter (Kaiser-windowed sinc).
const TAPS: usize = 16;
const PHASES: usize = 1024;

/// `PHASES + 1` rows of `TAPS` weights: row p delays by p / PHASES frames; tap j reads frame
/// `floor(pos) - TAPS/2 + 1 + j`. Flat to about 0.9 of Nyquist (21 kHz at 48 kHz).
fn sinc_table() -> &'static [[f32; TAPS]] {
    static T: std::sync::OnceLock<Vec<[f32; TAPS]>> = std::sync::OnceLock::new();
    T.get_or_init(|| {
        let beta = 7.0f64;
        let i0 = |x: f64| {
            // Modified Bessel function of the first kind, order 0.
            let (mut sum, mut term) = (1.0, 1.0);
            for k in 1..50 {
                term *= (x / 2.0) / k as f64;
                sum += term * term;
            }
            sum
        };
        let cutoff = 0.95;
        (0..=PHASES)
            .map(|p| {
                let frac = p as f64 / PHASES as f64;
                let mut row = [0f32; TAPS];
                let mut sum = 0.0;
                for (j, w) in row.iter_mut().enumerate() {
                    let x = j as f64 - (TAPS / 2 - 1) as f64 - frac;
                    let sinc = if x.abs() < 1e-12 {
                        1.0
                    } else {
                        (std::f64::consts::PI * cutoff * x).sin() / (std::f64::consts::PI * x)
                    };
                    let t = x / (TAPS / 2) as f64;
                    let win = if t.abs() >= 1.0 { 0.0 } else { i0(beta * (1.0 - t * t).sqrt()) / i0(beta) };
                    let v = sinc * win;
                    sum += v;
                    *w = v as f32;
                }
                // Unity gain at DC.
                for w in row.iter_mut() {
                    *w /= sum as f32;
                }
                row
            })
            .collect()
    })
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
    fn new(r: R, ch: usize, keep: i64, base: i64) -> Self {
        Source { r: BufReader::with_capacity(1 << 20, r), ch, keep, base, buf: Vec::new(), eof: false }
    }

    fn frames(&self) -> i64 {
        (self.buf.len() / self.ch) as i64
    }

    /// The source at `p`; between frames by windowed-sinc interpolation.
    fn read(&mut self, p: Pos, out: &mut [f32]) -> Result<()> {
        let x = match p {
            Pos::Whole(m) => return self.read_frame(m, out),
            Pos::Frac(x) => x,
        };
        let m0 = x.floor();
        let phase = ((x - m0) * PHASES as f64).round() as usize;
        let m0 = m0 as i64;
        if phase == 0 {
            return self.read_frame(m0, out);
        }
        if phase == PHASES {
            return self.read_frame(m0 + 1, out);
        }
        let first = m0 - (TAPS / 2) as i64 + 1;
        // Load up to the last tap (reading never drops frames ahead of the oldest one needed).
        self.read_frame(first + TAPS as i64 - 1, out)?;
        let row = &sinc_table()[phase];
        out.fill(0.0);
        for (j, w) in row.iter().enumerate() {
            let m = first + j as i64;
            if m < self.base || m >= self.base + self.frames() {
                continue;
            }
            let i = (m - self.base) as usize * self.ch;
            for (o, v) in out.iter_mut().zip(&self.buf[i..i + self.ch]) {
                *o += w * v;
            }
        }
        Ok(())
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

    fn dp(segments: Vec<PlanSegment>, gaps: Vec<crate::analyze::Gap>) -> DonorPlan {
        DonorPlan {
            donor: "d".into(),
            target_ref_track: 0,
            speed: Speed::ONE,
            segments,
            nudge: 0.0,
            segment_nudges: vec![],
            fill: !gaps.is_empty(),
            gaps,
            fill_gain_db: 0.0,
            audio: vec![],
            subs: vec![],
        }
    }

    fn pcm(v: &[u8]) -> Vec<f32> {
        v.chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect()
    }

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
        let plan = dp(
            vec![
                PlanSegment { start: 0.0, offset: 0.0, drift: 0.0 },
                PlanSegment { start: 10.0, offset: 5.0, drift: 0.0 },
            ],
            vec![Gap { start: 5.0, end: 10.0, kind: GapKind::Cut, uncertainty: 0.0, by_video: false, gain_db: None }],
        );
        let mut out = Vec::new();
        let w = Window { start: 0, end: 13, src_base: 0, fill_base: 0 };
        route(&plan, 1, 1, w, &src[..], Some(&orig[..]), &mut out, &crate::progress::Silent).unwrap();
        let want = [0.000, 0.001, 0.002, 0.003, 0.004, 0.005, 0.506, 0.507, 0.508, 0.509, 0.005, 0.006, 0.007];
        for (i, (g, w)) in pcm(&out).iter().zip(want).enumerate() {
            assert!((g - w).abs() < 1e-6, "frame {i}: {g} != {w}");
        }
    }

    #[test]
    fn routes_segments_with_offsets() {
        // Mono source counting 0..100; offset +2 frames, then -3 frames from frame 10.
        let src: Vec<u8> = (0..100).flat_map(|i| (i as f32).to_le_bytes()).collect();
        let plan = dp(
            vec![
                PlanSegment { start: 0.0, offset: 2.0, drift: 0.0 },
                PlanSegment { start: 10.0, offset: -3.0, drift: 0.0 },
            ],
            vec![],
        );
        let mut out = Vec::new();
        let w = Window { start: 0, end: 14, src_base: 0, fill_base: 0 };
        route(&plan, 1, 1, w, &src[..], None::<&[u8]>, &mut out, &crate::progress::Silent).unwrap();
        let v = pcm(&out);
        assert_eq!(&v[..4], &[0.0, 0.0, 0.0, 1.0]);
        assert_eq!(v[9], 7.0);
        assert_eq!(v[10], 6.0 * 0.0 + 8.0); // first crossfade frame: all old segment (n-2 = 8)
        assert_eq!(v[13], 16.0);
    }

    #[test]
    fn routes_a_window_from_a_seeked_source() {
        // The same plan, rendered only for frames 12..14 from a source that starts at frame 10.
        let src: Vec<u8> = (10..100).flat_map(|i| (i as f32).to_le_bytes()).collect();
        let plan = dp(
            vec![
                PlanSegment { start: 0.0, offset: 2.0, drift: 0.0 },
                PlanSegment { start: 10.0, offset: -3.0, drift: 0.0 },
            ],
            vec![],
        );
        let mut out = Vec::new();
        let w = Window { start: 12, end: 14, src_base: 10, fill_base: 0 };
        route(&plan, 1, 1, w, &src[..], None::<&[u8]>, &mut out, &crate::progress::Silent).unwrap();
        assert_eq!(pcm(&out), vec![15.0, 16.0]);
    }

    #[test]
    fn routes_drift_by_interpolation() {
        // A 0.01 cycles/frame sine; offset 0 at frame 0 drifting +1 frame per 1000 frames:
        // output frame n reads source position n - n/1000.
        let f = |x: f64| (2.0 * std::f64::consts::PI * 0.01 * x).sin();
        let src: Vec<u8> = (0..3000).flat_map(|i| (f(i as f64) as f32).to_le_bytes()).collect();
        let plan = dp(vec![PlanSegment { start: 0.0, offset: 0.0, drift: 0.001 }], vec![]);
        let mut out = Vec::new();
        let w = Window { start: 0, end: 2500, src_base: 0, fill_base: 0 };
        route(&plan, 1, 1, w, &src[..], None::<&[u8]>, &mut out, &crate::progress::Silent).unwrap();
        let v = pcm(&out);
        for n in (100..2400).step_by(37) {
            let want = f(n as f64 - n as f64 / 1000.0);
            assert!((v[n] as f64 - want).abs() < 2e-3, "frame {n}: {} != {want}", v[n]);
        }
    }

    #[test]
    fn retimes_subtitles_with_drift() {
        // Offset 1 s at 0, drifting 0.001 s/s: target t plays donor t - (1 + 0.001 t).
        let plan = dp(vec![PlanSegment { start: 0.0, offset: 1.0, drift: 0.001 }], vec![]);
        for t in [10.0, 500.0, 2000.0] {
            let d = t - (1.0 + 0.001 * t);
            assert!((plan.donor_to_target(d) - t).abs() < 1e-9);
        }
        assert!((plan.offset_at(500.0) - 1.5).abs() < 1e-12);
    }

    #[test]
    fn retimes_subtitles_piecewise() {
        let plan = dp(
            vec![
                PlanSegment { start: 0.0, offset: 1.0, drift: 0.0 },
                PlanSegment { start: 6.0, offset: 2.0, drift: 0.0 },
            ],
            vec![],
        );
        // Donor 4 s and later play with offset 2.
        assert_eq!(plan.donor_runs()[1].0, 4.0);
        assert!((plan.donor_to_target(3.0) - 4.0).abs() < 1e-9);
        assert!((plan.donor_to_target(10.0) - 12.0).abs() < 1e-9);
        let e = retime_expr(&plan);
        assert!(e.starts_with("setts=ts=max(0\\,if(gte(TS*TB\\,4.000000)"), "{e}");
    }

    #[test]
    fn output_names_list_the_languages() {
        let p = default_output(Path::new("/m/Film.mkv"), &["ger", "fre"]);
        assert_eq!(p, Path::new("/m/Film.ger.fre.mkv"));
        assert_eq!(default_output(Path::new("/m/Film.mp4"), &[]), Path::new("/m/Film.dub.mkv"));
    }
}
