//! Built-in preview player: the target's picture with the planned dub, or the target's original
//! audio, from any point of the timeline.
//!
//! One play session per start position:
//! - picture: ffmpeg decodes the target from the position as scaled RGBA frames;
//! - original: ffmpeg decodes the target's reference track;
//! - each dub: the donor decoded from a seek, stretched, and placed by `mux::route`, the very code
//!   that renders the mux, so the preview plays what will be written.
//!
//! The audio callback (cpal) advances every audio buffer in lockstep and plays the chosen one, so
//! switching between dub and original is instant and they stay aligned. The picture follows the
//! audio clock (frames handed to the device, minus its reported latency).

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use driftless_core::Tools;
use driftless_core::mux::{self, Window};
use driftless_core::plan::DonorPlan;
use driftless_core::probe::MediaInfo;
use driftless_core::progress::Silent;
use eframe::egui;
use std::collections::VecDeque;
use std::io::{Read, Write};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, TryRecvError, sync_channel};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Instant;

/// Picture width of the preview (height follows the aspect ratio).
const VIDEO_W: u32 = 960;
/// Audio buffered ahead per source.
const AHEAD_SECONDS: f64 = 3.0;
/// Length of an A/B half period.
pub const SWITCH_SECONDS: f64 = 2.0;
/// Preview length per play (the producers stop there).
const MAX_PLAY: f64 = 900.0;

/// One added audio track the player can play.
#[derive(Clone)]
pub struct Dub {
    pub label: String,
    pub donor: MediaInfo,
    pub track: usize,
    /// The donor's plan (offsets include its nudge).
    pub plan: DonorPlan,
}

/// A kept target audio track the player can play.
#[derive(Clone)]
pub struct Original {
    pub label: String,
    pub track: usize,
}

#[derive(Clone)]
pub struct Spec {
    pub target: MediaInfo,
    /// Target track the gaps are filled from.
    pub ref_track: usize,
    /// Kept target audio tracks, in output order.
    pub originals: Vec<Original>,
    /// Added audio tracks, in output order (after the originals).
    pub dubs: Vec<Dub>,
}

impl Spec {
    /// Playable tracks in output order: originals, then dubs.
    pub fn labels(&self) -> Vec<String> {
        self.originals.iter().map(|o| o.label.clone()).chain(self.dubs.iter().map(|d| d.label.clone())).collect()
    }

    pub fn dub(&self, track: usize) -> Option<&Dub> {
        track.checked_sub(self.originals.len()).and_then(|i| self.dubs.get(i))
    }

    /// The other side of an A/B comparison: a dub against the reference original, an original
    /// against the first dub.
    pub fn partner(&self, track: usize) -> Option<usize> {
        if self.dub(track).is_some() {
            (!self.originals.is_empty())
                .then(|| self.originals.iter().position(|o| o.track == self.ref_track).unwrap_or(0))
        } else if !self.dubs.is_empty() {
            Some(self.originals.len())
        } else {
            None
        }
    }
}

/// What the listener hears: one track (index into [`Spec::labels`]), optionally alternating with
/// its partner every [`SWITCH_SECONDS`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Listen {
    pub track: usize,
    pub alternate: bool,
}

/// A bounded PCM queue shared by a producer thread and the audio callback.
struct Pcm {
    q: Mutex<VecDeque<f32>>,
    cv: Condvar,
    done: AtomicBool,
}

impl Pcm {
    fn new() -> Arc<Self> {
        Arc::new(Pcm { q: Mutex::new(VecDeque::new()), cv: Condvar::new(), done: AtomicBool::new(false) })
    }
}

/// Writer side of a `Pcm` (f32 LE bytes in), blocking while the queue is full.
struct PcmWriter {
    pcm: Arc<Pcm>,
    cap: usize,
    stop: Arc<AtomicBool>,
    pending: Vec<u8>,
}

impl Write for PcmWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.pending.extend_from_slice(buf);
        let whole = self.pending.len() / 4 * 4;
        let samples: Vec<f32> =
            self.pending[..whole].chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect();
        self.pending.drain(..whole);
        let mut q = self.pcm.q.lock().unwrap();
        while q.len() + samples.len() > self.cap {
            if self.stop.load(Ordering::Relaxed) {
                return Err(std::io::Error::other("stopped"));
            }
            q = self.pcm.cv.wait_timeout(q, std::time::Duration::from_millis(50)).unwrap().0;
        }
        q.extend(samples);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

struct Shared {
    rate: u32,
    /// Index 0: original; 1..: dubs.
    pcm: Vec<Arc<Pcm>>,
    /// The track heard, and the one alternated with (`usize::MAX`: none).
    listen_a: AtomicUsize,
    listen_b: AtomicUsize,
    /// Stereo frames handed to the device.
    played: AtomicU64,
    /// Device latency in frames (callback to playback).
    latency: AtomicU64,
    paused: AtomicBool,
}

/// Decoded frames with their target time.
type FrameRx = Receiver<(f64, Vec<u8>)>;

/// How the picture is shown: the target alone, or target and donor split side by side or one
/// above the other.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum CompareMode {
    #[default]
    Off,
    /// Target left, donor right of a vertical split.
    Vertical,
    /// Target above, donor below a horizontal split.
    Horizontal,
}

/// The donor whose picture the compare mode shows.
#[derive(Clone)]
pub struct CompareSource {
    pub donor: MediaInfo,
    pub plan: DonorPlan,
    pub size: [usize; 2],
}

impl CompareSource {
    /// Donor time shown at target time `t`.
    pub fn donor_time(&self, t: f64) -> f64 {
        (t - self.plan.offset_at(t)) * self.plan.speed.factor
    }
}

struct Session {
    start: f64,
    shared: Arc<Shared>,
    stop: Arc<AtomicBool>,
    video: Option<Receiver<(f64, Vec<u8>)>>,
    pending_frame: Option<(f64, Vec<u8>)>,
    /// Compare sides that show a donor: their picture streams.
    video_side: [Option<FrameRx>; 2],
    pending_side: [Option<(f64, Vec<u8>)>; 2],
    _stream: Option<cpal::Stream>,
    /// Fallback clock without an audio device.
    wall: Instant,
}

impl Drop for Session {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        for p in &self.shared.pcm {
            p.cv.notify_all();
        }
    }
}

pub struct Player {
    tools: Tools,
    spec: Option<Spec>,
    pub position: f64,
    pub listen: Listen,
    /// Play only `[anchor - 5 s, anchor + 5 s]`, repeatedly.
    pub looping: bool,
    loop_anchor: f64,
    session: Option<Session>,
    texture: Option<egui::TextureHandle>,
    /// Time of the picture shown.
    pub frame_time: Option<f64>,
    still_rx: Option<Receiver<(f64, Vec<u8>)>>,
    still_wanted: Option<f64>,
    pub size: [usize; 2],
    pub error: Option<String>,
    pub compare_mode: CompareMode,
    /// Split position, 0..1 of the picture's width (vertical) or height (horizontal).
    pub split: f32,
    /// The two compare sides (first: left/top): `None` = the target, else a donor.
    compare: [Option<CompareSource>; 2],
    texture_side: [Option<egui::TextureHandle>; 2],
    still_side_rx: [Option<FrameRx>; 2],
}

impl Player {
    pub fn new(tools: Tools) -> Self {
        Player {
            tools,
            spec: None,
            position: 0.0,
            listen: Listen::default(),
            looping: false,
            loop_anchor: 0.0,
            session: None,
            texture: None,
            frame_time: None,
            still_rx: None,
            still_wanted: None,
            size: [VIDEO_W as usize, 400],
            error: None,
            compare_mode: CompareMode::Off,
            split: 0.5,
            compare: [None, None],
            texture_side: [None, None],
            still_side_rx: [None, None],
        }
    }

    pub fn spec(&self) -> Option<&Spec> {
        self.spec.as_ref()
    }

    /// New target, dubs or plan: restart playback where it is.
    pub fn set_spec(&mut self, spec: Option<Spec>) {
        let target_changed = match (&self.spec, &spec) {
            (Some(a), Some(b)) => a.target.path != b.target.path,
            _ => true,
        };
        let playing = self.playing();
        self.session = None;
        if let Some(s) = &spec {
            if let Some(v) = &s.target.video {
                let h = (VIDEO_W as f64 * v.height as f64 / v.width.max(1) as f64 / 2.0).round() as usize * 2;
                self.size = [VIDEO_W as usize, h.max(2)];
            }
            if self.listen.track >= s.originals.len() + s.dubs.len() {
                self.listen.track = 0;
            }
        }
        self.spec = spec;
        if target_changed {
            self.texture = None;
            self.frame_time = None;
            self.position = 0.0;
            self.request_still();
        }
        if playing {
            self.play();
        }
    }

    /// The two compare sides (first: left/top), `None` = the target; restarts playback when they
    /// change.
    pub fn set_compare(&mut self, sides: [Option<(MediaInfo, DonorPlan)>; 2]) {
        let src = sides.map(|c| {
            c.and_then(|(donor, plan)| {
                let v = donor.video.as_ref()?;
                let h = ((VIDEO_W as f64 * v.height as f64 / v.width.max(1) as f64 / 2.0).round() as usize * 2).max(2);
                Some(CompareSource { donor, plan, size: [VIDEO_W as usize, h] })
            })
        });
        let same = |a: &Option<CompareSource>, b: &Option<CompareSource>| match (a, b) {
            (Some(a), Some(b)) => {
                a.donor.path == b.donor.path
                    && a.plan.segments.len() == b.plan.segments.len()
                    && a.plan
                        .segments
                        .iter()
                        .zip(&b.plan.segments)
                        .all(|(x, y)| x.offset == y.offset && x.start == y.start)
            }
            (None, None) => true,
            _ => false,
        };
        if same(&self.compare[0], &src[0]) && same(&self.compare[1], &src[1]) {
            return;
        }
        self.compare = src;
        self.texture_side = [None, None];
        if self.compare_mode != CompareMode::Off {
            if self.playing() { self.play() } else { self.request_still() }
        }
    }

    /// A compare side's picture.
    pub fn side_texture(&self, k: usize) -> Option<&egui::TextureHandle> {
        match &self.compare[k] {
            None => self.texture.as_ref(),
            Some(_) => self.texture_side[k].as_ref(),
        }
    }

    /// A compare side's picture size in pixels.
    pub fn side_size(&self, k: usize) -> [usize; 2] {
        self.compare[k].as_ref().map(|c| c.size).unwrap_or(self.size)
    }

    pub fn set_compare_mode(&mut self, m: CompareMode) {
        let was = self.compare_mode != CompareMode::Off;
        self.compare_mode = m;
        if (m != CompareMode::Off) != was {
            if self.playing() { self.play() } else { self.request_still() }
        }
    }

    /// The donor sides decoded in compare mode.
    fn comparing(&self) -> [Option<CompareSource>; 2] {
        if self.compare_mode == CompareMode::Off { [None, None] } else { self.compare.clone() }
    }

    /// Jump by `secs` (keeps playing when playing).
    pub fn skip(&mut self, secs: f64) {
        let t = self.position + secs;
        self.seek(t);
    }

    /// Pause and move one target frame back (`dir < 0`) or forward.
    pub fn step_frame(&mut self, dir: i32) {
        let fps =
            self.spec.as_ref().and_then(|s| s.target.fps()).map(|f| f.to_f64()).filter(|f| *f > 1.0).unwrap_or(24.0);
        // Snap to the frame grid so repeated steps do not drift.
        let k = (self.position * fps).round() + dir as f64;
        self.session = None;
        self.position = (k / fps).clamp(0.0, self.duration().max(0.0));
        self.request_still();
    }

    /// The loop range while looping.
    pub fn loop_range(&self) -> Option<(f64, f64)> {
        self.looping.then(|| ((self.loop_anchor - 5.0).max(0.0), self.loop_anchor + 5.0))
    }

    /// The track audible right now (with A/B alternation), index into [`Spec::labels`].
    pub fn hearing(&self) -> usize {
        let (a, b) = self.sources(self.listen);
        match (&self.session, b) {
            (Some(s), b) if b != usize::MAX => {
                let half = (SWITCH_SECONDS * s.shared.rate as f64) as u64;
                if (s.shared.played.load(Ordering::Relaxed) / half.max(1)) % 2 == 1 { b } else { a }
            }
            _ => a,
        }
    }

    pub fn playing(&self) -> bool {
        self.session.is_some()
    }

    pub fn duration(&self) -> f64 {
        self.spec.as_ref().map(|s| s.target.duration).unwrap_or(0.0)
    }

    pub fn texture(&self) -> Option<&egui::TextureHandle> {
        self.texture.as_ref()
    }

    pub fn set_listen(&mut self, l: Listen) {
        self.listen = l;
        let (a, b) = self.sources(l);
        if let Some(s) = &self.session {
            s.shared.listen_a.store(a, Ordering::Relaxed);
            s.shared.listen_b.store(b, Ordering::Relaxed);
        }
    }

    /// PCM source indices for a choice (`usize::MAX`: no alternation).
    fn sources(&self, l: Listen) -> (usize, usize) {
        let b = if l.alternate { self.spec.as_ref().and_then(|s| s.partner(l.track)) } else { None };
        (l.track, b.unwrap_or(usize::MAX))
    }

    /// Turn the loop on (pinned to the 10 s around the playhead now) or off.
    pub fn set_looping(&mut self, on: bool) {
        self.looping = on;
        if on {
            self.loop_anchor = self.position;
        }
    }

    pub fn seek(&mut self, t: f64) {
        self.position = t.clamp(0.0, self.duration().max(0.0));
        if self.playing() {
            self.play();
        } else {
            self.request_still();
        }
    }

    pub fn toggle(&mut self) {
        if self.playing() { self.pause() } else { self.play() }
    }

    pub fn pause(&mut self) {
        self.session = None;
        self.request_still();
    }

    pub fn play(&mut self) {
        self.session = None;
        let Some(spec) = self.spec.clone() else { return };
        // A loop stays where it was turned on: play inside it from the playhead, else from its start.
        let start = match self.loop_range() {
            Some((a, b)) if self.position < a || self.position >= b => a,
            _ => self.position,
        };
        self.position = start;
        let compare = self.comparing();
        match start_session(&self.tools, &spec, start, self.sources(self.listen), self.size, compare) {
            Ok(s) => {
                self.error = None;
                self.session = Some(s);
            }
            Err(e) => self.error = Some(e),
        }
    }

    /// Advance the clock, show due frames. Call once per UI frame.
    pub fn update(&mut self, ctx: &egui::Context) {
        if let Some(rx) = &self.still_rx {
            match rx.try_recv() {
                Ok((t, px)) => {
                    self.show(ctx, t, px);
                    self.still_rx = None;
                }
                Err(TryRecvError::Disconnected) => self.still_rx = None,
                Err(TryRecvError::Empty) => ctx.request_repaint_after(std::time::Duration::from_millis(50)),
            }
        }
        for k in 0..2 {
            if let Some(rx) = &self.still_side_rx[k] {
                match rx.try_recv() {
                    Ok((_, px)) => {
                        self.show_side(ctx, k, px);
                        self.still_side_rx[k] = None;
                    }
                    Err(TryRecvError::Disconnected) => self.still_side_rx[k] = None,
                    Err(TryRecvError::Empty) => ctx.request_repaint_after(std::time::Duration::from_millis(50)),
                }
            }
        }
        let Some(s) = &mut self.session else { return };
        let clock = match s._stream {
            Some(_) => {
                let played = s.shared.played.load(Ordering::Relaxed) as f64;
                let lat = s.shared.latency.load(Ordering::Relaxed) as f64;
                s.start + ((played - lat).max(0.0)) / s.shared.rate as f64
            }
            None => s.start + s.wall.elapsed().as_secs_f64(),
        };
        self.position = clock;
        let mut newest = None;
        if let Some(rx) = &s.video {
            loop {
                if s.pending_frame.is_none() {
                    match rx.try_recv() {
                        Ok(f) => s.pending_frame = Some(f),
                        Err(_) => break,
                    }
                }
                match &s.pending_frame {
                    Some((t, _)) if *t <= clock + 0.01 => newest = s.pending_frame.take(),
                    _ => break,
                }
            }
        }
        let mut newest_side: [Option<(f64, Vec<u8>)>; 2] = [None, None];
        for k in 0..2 {
            let Some(rx) = &s.video_side[k] else { continue };
            loop {
                if s.pending_side[k].is_none() {
                    match rx.try_recv() {
                        Ok(f) => s.pending_side[k] = Some(f),
                        Err(_) => break,
                    }
                }
                match &s.pending_side[k] {
                    Some((t, _)) if *t <= clock + 0.01 => newest_side[k] = s.pending_side[k].take(),
                    _ => break,
                }
            }
        }
        let done = !s.shared.pcm.is_empty()
            && s.shared.pcm.iter().all(|p| p.done.load(Ordering::Relaxed) && p.q.lock().unwrap().is_empty());
        if let Some((t, px)) = newest {
            self.show(ctx, t, px);
        }
        for (k, f) in newest_side.into_iter().enumerate() {
            if let Some((_, px)) = f {
                self.show_side(ctx, k, px);
            }
        }
        let dur = self.duration();
        if self.looping && self.position > self.loop_anchor + 5.0 {
            self.play();
        } else if done || self.position >= dur {
            self.session = None;
        }
        ctx.request_repaint();
    }

    fn show(&mut self, ctx: &egui::Context, t: f64, px: Vec<u8>) {
        let [w, h] = self.size;
        if px.len() != w * h * 4 {
            return;
        }
        let img = egui::ColorImage::from_rgba_unmultiplied([w, h], &px);
        match &mut self.texture {
            Some(tex) => tex.set(img, egui::TextureOptions::LINEAR),
            None => self.texture = Some(ctx.load_texture("preview", img, egui::TextureOptions::LINEAR)),
        }
        self.frame_time = Some(t);
    }

    fn show_side(&mut self, ctx: &egui::Context, k: usize, px: Vec<u8>) {
        let Some(c) = &self.compare[k] else { return };
        let [w, h] = c.size;
        if px.len() != w * h * 4 {
            return;
        }
        let img = egui::ColorImage::from_rgba_unmultiplied([w, h], &px);
        match &mut self.texture_side[k] {
            Some(tex) => tex.set(img, egui::TextureOptions::LINEAR),
            None => {
                self.texture_side[k] =
                    Some(ctx.load_texture(format!("preview-side{k}"), img, egui::TextureOptions::LINEAR))
            }
        }
    }

    /// Decode the single frame at the position (paused display).
    fn request_still(&mut self) {
        for (k, c) in self.comparing().into_iter().enumerate() {
            let Some(c) = c else { continue };
            let (tx, rx) = sync_channel(1);
            let (tools, d) = (self.tools.clone(), c.donor_time(self.position));
            std::thread::spawn(move || {
                if let Ok(mut p) =
                    video_cmd(&tools, &c.donor.path, d, c.size, None).arg("-frames:v").arg("1").spawn_piped()
                {
                    let mut px = vec![0u8; c.size[0] * c.size[1] * 4];
                    if p.stdout.take().is_some_and(|mut o| o.read_exact(&mut px).is_ok()) {
                        let _ = tx.send((d, px));
                    }
                    let _ = p.kill();
                    let _ = p.wait();
                }
            });
            self.still_side_rx[k] = Some(rx);
        }
        let Some(spec) = &self.spec else { return };
        if spec.target.video.is_none() || self.still_wanted == Some(self.position) && self.still_rx.is_some() {
            return;
        }
        let (tx, rx) = sync_channel(1);
        let (tools, path, t, size) = (self.tools.clone(), spec.target.path.clone(), self.position, self.size);
        std::thread::spawn(move || {
            if let Ok(mut c) = video_cmd(&tools, &path, t, size, None).arg("-frames:v").arg("1").spawn_piped() {
                let mut px = vec![0u8; size[0] * size[1] * 4];
                if c.stdout.take().is_some_and(|mut o| o.read_exact(&mut px).is_ok()) {
                    let _ = tx.send((t, px));
                }
                let _ = c.kill();
                let _ = c.wait();
            }
        });
        self.still_rx = Some(rx);
        self.still_wanted = Some(self.position);
    }
}

trait SpawnPiped {
    fn spawn_piped(&mut self) -> std::io::Result<std::process::Child>;
}

impl SpawnPiped for std::process::Command {
    fn spawn_piped(&mut self) -> std::io::Result<std::process::Child> {
        self.stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn()
    }
}

/// ffmpeg decoding the target picture from `t` as RGBA at `size`.
fn video_cmd(
    tools: &Tools,
    path: &std::path::Path,
    t: f64,
    size: [usize; 2],
    fps: Option<f64>,
) -> std::process::Command {
    let mut c = tools.ffmpeg();
    c.args(["-ss", &format!("{:.3}", t.max(0.0)), "-threads", "0", "-i"]).arg(path);
    let rate = fps.map(|f| format!("fps={f:.6},")).unwrap_or_default();
    c.args(["-map", "0:V:0", "-an", "-sn", "-dn"])
        .args(["-vf", &format!("{rate}scale={}:{}:flags=bilinear,format=rgba", size[0], size[1])])
        .args(["-f", "rawvideo", "pipe:1"]);
    c
}

/// Decode a file's picture from `file_start` at `fps`; frames are stamped with `to_target(file time)`.
fn spawn_video(
    tools: &Tools,
    path: &std::path::Path,
    file_start: f64,
    size: [usize; 2],
    fps: f64,
    stop: Arc<AtomicBool>,
    to_target: impl Fn(f64) -> f64 + Send + 'static,
) -> Receiver<(f64, Vec<u8>)> {
    let (tx, rx): (SyncSender<(f64, Vec<u8>)>, _) = sync_channel(6);
    let (tools, path) = (tools.clone(), path.to_path_buf());
    std::thread::spawn(move || {
        let Ok(mut c) = video_cmd(&tools, &path, file_start, size, Some(fps)).spawn_piped() else { return };
        let mut out = c.stdout.take().unwrap();
        let n = size[0] * size[1] * 4;
        let mut k = 0u64;
        while !stop.load(Ordering::Relaxed) {
            let mut px = vec![0u8; n];
            if out.read_exact(&mut px).is_err() {
                break;
            }
            if tx.send((to_target(file_start + k as f64 / fps), px)).is_err() {
                break;
            }
            k += 1;
        }
        let _ = c.kill();
        let _ = c.wait();
    });
    rx
}

fn start_session(
    tools: &Tools,
    spec: &Spec,
    start: f64,
    listen: (usize, usize),
    size: [usize; 2],
    compare: [Option<CompareSource>; 2],
) -> Result<Session, String> {
    let stop = Arc::new(AtomicBool::new(false));
    let (stream_cfg, device) = output_device();
    let rate = stream_cfg.as_ref().map(|c| c.0.sample_rate.0).unwrap_or(48_000);
    let n_orig = spec.originals.len();
    let pcm: Vec<Arc<Pcm>> = (0..n_orig + spec.dubs.len()).map(|_| Pcm::new()).collect();
    let shared = Arc::new(Shared {
        rate,
        pcm: pcm.clone(),
        listen_a: AtomicUsize::new(listen.0),
        listen_b: AtomicUsize::new(listen.1),
        played: AtomicU64::new(0),
        latency: AtomicU64::new(0),
        paused: AtomicBool::new(false),
    });
    let cap = (AHEAD_SECONDS * rate as f64) as usize * 2;
    let end = (start + MAX_PLAY).min(spec.target.duration);

    // Original audio tracks.
    for (k, o) in spec.originals.iter().enumerate() {
        let (tools, target, track, out, stop) =
            (tools.clone(), spec.target.clone(), o.track, pcm[k].clone(), stop.clone());
        std::thread::spawn(move || {
            if let Ok(mut c) = mux::ref_decoder(&tools, &target, track, rate, 2, Some(start)) {
                let mut src = c.stdout.take().unwrap();
                let mut w = PcmWriter { pcm: out.clone(), cap, stop: stop.clone(), pending: vec![] };
                let mut buf = vec![0u8; 1 << 15];
                let total = ((end - start) * rate as f64) as usize * 8;
                let mut written = 0;
                while written < total && !stop.load(Ordering::Relaxed) {
                    match src.read(&mut buf) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            if w.write_all(&buf[..n]).is_err() {
                                break;
                            }
                            written += n;
                        }
                    }
                }
                let _ = c.kill();
                let _ = c.wait();
            }
            out.done.store(true, Ordering::Relaxed);
        });
    }
    // Each dub, rendered by the mux's router over [start, end].
    for (i, d) in spec.dubs.iter().enumerate() {
        let (tools, target, d, out, stop) =
            (tools.clone(), spec.target.clone(), d.clone(), pcm[n_orig + i].clone(), stop.clone());
        let ref_track = spec.ref_track;
        std::thread::spawn(move || {
            let _ = route_dub(&tools, &target, ref_track, &d, rate, start, end, &out, cap, &stop);
            out.done.store(true, Ordering::Relaxed);
        });
    }
    // Picture: the target, and in compare mode the donor placed through the plan (the offset at
    // the start holds for the session; a new session starts at every seek).
    let video = spec.target.video.as_ref().map(|v| {
        let fps = v.fps.map(|f| f.to_f64()).filter(|f| *f > 1.0).unwrap_or(24.0);
        spawn_video(tools, &spec.target.path, start, size, fps, stop.clone(), |t| t)
    });
    let video_side = compare.map(|c| {
        let c = c?;
        let v = c.donor.video.as_ref()?;
        let fps = v.fps.map(|f| f.to_f64()).filter(|f| *f > 1.0).unwrap_or(24.0);
        let (off, speed) = (c.plan.offset_at(start), c.plan.speed.factor);
        Some(spawn_video(tools, &c.donor.path, c.donor_time(start).max(0.0), c.size, fps, stop.clone(), move |d| {
            d / speed + off
        }))
    });
    // No audio to play (every track unticked): picture only, on the wall clock.
    let stream = match (stream_cfg, device) {
        (Some((cfg, fmt)), Some(dev)) if !pcm.is_empty() => Some(build_stream(&dev, &cfg, fmt, shared.clone())?),
        _ => None,
    };
    Ok(Session {
        start,
        shared,
        stop,
        video,
        pending_frame: None,
        video_side,
        pending_side: [None, None],
        _stream: stream,
        wall: Instant::now(),
    })
}

#[allow(clippy::too_many_arguments)]
fn route_dub(
    tools: &Tools,
    target: &MediaInfo,
    ref_track: usize,
    d: &Dub,
    rate: u32,
    start: f64,
    end: f64,
    out: &Arc<Pcm>,
    cap: usize,
    stop: &Arc<AtomicBool>,
) -> anyhow::Result<()> {
    let dp = &d.plan;
    let ds = d.donor.audio.get(d.track).ok_or_else(|| anyhow::anyhow!("no donor track"))?;
    // Earliest stretched-donor time the window can read (largest offset, crossfade margin).
    let max_off = dp.segments.iter().map(|s| s.offset).fold(f64::MIN, f64::max);
    let m0 = (start - max_off - 0.5).max(0.0);
    let mut dec =
        mux::decoder(tools, &d.donor.path, d.track, dp.speed, ds.sample_rate, rate, 2, Some(m0 * dp.speed.factor))?;
    let mut fill = if dp.fill { Some(mux::ref_decoder(tools, target, ref_track, rate, 2, Some(start))?) } else { None };
    let r = rate as f64;
    let w = Window {
        start: (start * r).round() as i64,
        end: (end * r).round() as i64,
        src_base: (m0 * r).round() as i64,
        fill_base: (start * r).round() as i64,
    };
    let writer = PcmWriter { pcm: out.clone(), cap, stop: stop.clone(), pending: vec![] };
    let res = mux::route(
        dp,
        rate,
        2,
        w,
        dec.stdout.take().unwrap(),
        fill.as_mut().and_then(|f| f.stdout.take()),
        writer,
        &Silent,
    );
    let _ = dec.kill();
    let _ = dec.wait();
    if let Some(mut f) = fill {
        let _ = f.kill();
        let _ = f.wait();
    }
    res.map(|_| ())
}

type DeviceConfig = (cpal::StreamConfig, cpal::SampleFormat);

/// The default output device with a stereo-capable config, 48 kHz when offered.
fn output_device() -> (Option<DeviceConfig>, Option<cpal::Device>) {
    let host = cpal::default_host();
    let Some(dev) = host.default_output_device() else { return (None, None) };
    let preferred = dev.supported_output_configs().ok().and_then(|mut it| {
        it.find(|c| {
            c.channels() >= 2
                && matches!(c.sample_format(), cpal::SampleFormat::F32 | cpal::SampleFormat::I16)
                && c.min_sample_rate().0 <= 48_000
                && c.max_sample_rate().0 >= 48_000
        })
        .map(|c| c.with_sample_rate(cpal::SampleRate(48_000)))
    });
    let cfg = preferred.or_else(|| dev.default_output_config().ok());
    match cfg {
        Some(c) => (Some((c.config(), c.sample_format())), Some(dev)),
        None => (None, None),
    }
}

fn build_stream(
    dev: &cpal::Device,
    cfg: &cpal::StreamConfig,
    fmt: cpal::SampleFormat,
    shared: Arc<Shared>,
) -> Result<cpal::Stream, String> {
    let channels = cfg.channels as usize;
    let err = |e| eprintln!("audio stream error: {e}");
    let stream = match fmt {
        cpal::SampleFormat::F32 => dev.build_output_stream(
            cfg,
            move |out: &mut [f32], info: &cpal::OutputCallbackInfo| fill(&shared, out, channels, info, |x| x),
            err,
            None,
        ),
        cpal::SampleFormat::I16 => dev.build_output_stream(
            cfg,
            move |out: &mut [i16], info: &cpal::OutputCallbackInfo| {
                fill(&shared, out, channels, info, |x| (x.clamp(-1.0, 1.0) * i16::MAX as f32) as i16)
            },
            err,
            None,
        ),
        f => return Err(format!("unsupported audio sample format {f:?}")),
    }
    .map_err(|e| format!("audio output: {e}"))?;
    stream.play().map_err(|e| format!("audio output: {e}"))?;
    Ok(stream)
}

/// Audio callback: take one stereo frame from every source while all have one, play the chosen.
fn fill<T: Copy + Default>(
    shared: &Shared,
    out: &mut [T],
    channels: usize,
    info: &cpal::OutputCallbackInfo,
    conv: impl Fn(f32) -> T,
) {
    if let Some(lat) = info.timestamp().playback.duration_since(&info.timestamp().callback) {
        shared.latency.store((lat.as_secs_f64() * shared.rate as f64) as u64, Ordering::Relaxed);
    }
    let frames = out.len() / channels;
    let mut queues: Vec<_> = shared.pcm.iter().map(|p| p.q.lock().unwrap()).collect();
    let available = queues
        .iter()
        .zip(&shared.pcm)
        .map(|(q, p)| if p.done.load(Ordering::Relaxed) && q.is_empty() { usize::MAX } else { q.len() / 2 })
        .min()
        .unwrap_or(0);
    let n = if shared.paused.load(Ordering::Relaxed) { 0 } else { available.min(frames) };
    let (la, lb) = (shared.listen_a.load(Ordering::Relaxed), shared.listen_b.load(Ordering::Relaxed));
    let played = shared.played.load(Ordering::Relaxed);
    let half = (SWITCH_SECONDS * shared.rate as f64) as u64;
    for f in 0..frames {
        let mut l = 0.0;
        let mut r = 0.0;
        if f < n {
            let src = if lb != usize::MAX && ((played + f as u64) / half.max(1)) % 2 == 1 { lb } else { la };
            for (i, q) in queues.iter_mut().enumerate() {
                let a = q.pop_front().unwrap_or(0.0);
                let b = q.pop_front().unwrap_or(0.0);
                if i == src {
                    l = a;
                    r = b;
                }
            }
        }
        let o = &mut out[f * channels..(f + 1) * channels];
        for (c, s) in o.iter_mut().enumerate() {
            *s = conv(match c {
                0 => l,
                1 => r,
                _ => 0.0,
            });
        }
    }
    drop(queues);
    for p in &shared.pcm {
        p.cv.notify_all();
    }
    shared.played.fetch_add(n as u64, Ordering::Relaxed);
}
