//! Data for the timeline's picture and audio lanes, loaded in the background: thumbnails across the
//! target, and the target's audio level (the analysis envelope, from the cache once analyzed).

use driftless_core::Tools;
use driftless_core::decode;
use driftless_core::probe::MediaInfo;
use driftless_core::progress::Silent;
use eframe::egui;
use std::io::Read;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, channel};

pub const THUMBS: usize = 64;
const THUMB_W: usize = 128;
/// Points of the level lane.
const LEVEL_POINTS: usize = 3000;

pub struct Lanes {
    pub duration: f64,
    /// Thumbnail times and textures (filled as they arrive).
    pub thumbs: Vec<(f64, Option<egui::TextureHandle>)>,
    thumb_h: usize,
    thumb_rx: Option<Receiver<(usize, Vec<u8>)>>,
    /// Audio level per point, 0..1.
    pub level: Option<Vec<f32>>,
    level_rx: Option<Receiver<Vec<f32>>>,
    pub level_loading: bool,
    /// Per donor (app index): the dub's level over the donor's own time, and that duration.
    pub donor_levels: Vec<(usize, Vec<f32>, f64)>,
    donor_rx: Option<Receiver<(usize, Vec<f32>, f64)>>,
}

impl Lanes {
    pub fn empty() -> Self {
        Lanes {
            duration: 0.0,
            thumbs: vec![],
            thumb_h: 0,
            thumb_rx: None,
            level: None,
            level_rx: None,
            level_loading: false,
            donor_levels: vec![],
            donor_rx: None,
        }
    }

    /// Start loading thumbnails of a newly chosen target.
    pub fn for_target(tools: &Tools, t: &MediaInfo) -> Self {
        let mut l = Lanes::empty();
        l.duration = t.duration;
        let Some(v) = &t.video else { return l };
        if t.duration <= 0.0 {
            return l;
        }
        let h = ((THUMB_W as f64 * v.height as f64 / v.width.max(1) as f64 / 2.0).round() as usize * 2).max(2);
        l.thumb_h = h;
        l.thumbs = (0..THUMBS).map(|k| ((k as f64 + 0.5) * t.duration / THUMBS as f64, None)).collect();
        let (tx, rx) = channel();
        let next = Arc::new(AtomicUsize::new(0));
        let times: Arc<Vec<f64>> = Arc::new(l.thumbs.iter().map(|x| x.0).collect());
        for _ in 0..3 {
            let (tools, path, tx, next, times) =
                (tools.clone(), t.path.clone(), tx.clone(), next.clone(), times.clone());
            std::thread::spawn(move || {
                loop {
                    let k = next.fetch_add(1, Ordering::Relaxed);
                    let Some(&time) = times.get(k) else { break };
                    let mut c = tools.ffmpeg();
                    c.args(["-ss", &format!("{time:.3}"), "-i"])
                        .arg(&path)
                        .args(["-map", "0:V:0", "-frames:v", "1", "-an", "-sn", "-dn"])
                        .args(["-vf", &format!("scale={THUMB_W}:{h}:flags=area,format=rgba")])
                        .args(["-f", "rawvideo", "pipe:1"])
                        .stdin(std::process::Stdio::null())
                        .stdout(std::process::Stdio::piped())
                        .stderr(std::process::Stdio::null());
                    let Ok(mut child) = c.spawn() else { break };
                    let mut px = vec![0u8; THUMB_W * h * 4];
                    let ok = child.stdout.take().is_some_and(|mut o| o.read_exact(&mut px).is_ok());
                    let _ = child.wait();
                    if ok && tx.send((k, px)).is_err() {
                        break;
                    }
                }
            });
        }
        l.thumb_rx = Some(rx);
        l
    }

    /// Load the target's audio level (cheap once the analysis cached the envelope).
    pub fn load_level(&mut self, tools: &Tools, t: &MediaInfo, track: usize) {
        let (tx, rx) = channel();
        let (tools, t) = (tools.clone(), t.clone());
        std::thread::spawn(move || {
            let cache = decode::default_cache_dir();
            if let Ok(env) = decode::envelope(&tools, &t.path, track, t.duration, cache.as_deref(), &Silent) {
                let _ = tx.send(level_points(&env.data));
            }
        });
        self.level_rx = Some(rx);
        self.level_loading = true;
    }

    /// Load the level of each donor's dub (cached by the analysis): `(app index, donor, track)`.
    pub fn load_donor_levels(&mut self, tools: &Tools, jobs: Vec<(usize, MediaInfo, usize)>) {
        let (tx, rx) = channel();
        let tools = tools.clone();
        self.donor_levels.clear();
        std::thread::spawn(move || {
            let cache = decode::default_cache_dir();
            for (i, d, track) in jobs {
                if let Ok(env) = decode::envelope(&tools, &d.path, track, d.duration, cache.as_deref(), &Silent) {
                    let dur = env.duration();
                    if tx.send((i, level_points(&env.data), dur)).is_err() {
                        break;
                    }
                }
            }
        });
        self.donor_rx = Some(rx);
    }

    /// Pick up finished background work. Returns true while work is pending.
    pub fn poll(&mut self, ctx: &egui::Context) -> bool {
        if let Some(rx) = &self.thumb_rx {
            while let Ok((k, px)) = rx.try_recv() {
                let img = egui::ColorImage::from_rgba_unmultiplied([THUMB_W, self.thumb_h], &px);
                let tex = ctx.load_texture(format!("thumb{k}"), img, egui::TextureOptions::LINEAR);
                if let Some(slot) = self.thumbs.get_mut(k) {
                    slot.1 = Some(tex);
                }
            }
        }
        if let Some(rx) = &self.donor_rx {
            while let Ok(x) = rx.try_recv() {
                self.donor_levels.retain(|d| d.0 != x.0);
                self.donor_levels.push(x);
            }
        }
        if let Some(rx) = &self.level_rx {
            if let Ok(v) = rx.try_recv() {
                self.level = Some(v);
                self.level_rx = None;
                self.level_loading = false;
            }
        }
        let pending = self.thumbs.iter().any(|t| t.1.is_none()) && self.thumb_rx.is_some() || self.level_rx.is_some();
        if pending {
            ctx.request_repaint_after(std::time::Duration::from_millis(200));
        }
        pending
    }
}

/// Peak level per point, scaled between the 5th and 99.5th percentile.
fn level_points(env: &[f32]) -> Vec<f32> {
    if env.is_empty() {
        return vec![];
    }
    let per = env.len().div_ceil(LEVEL_POINTS).max(1);
    let peaks: Vec<f32> = env.chunks(per).map(|c| c.iter().copied().fold(f32::MIN, f32::max)).collect();
    let mut sorted = peaks.clone();
    sorted.sort_by(f32::total_cmp);
    let lo = sorted[(sorted.len() as f32 * 0.05) as usize];
    let hi = sorted[((sorted.len() as f32 * 0.995) as usize).min(sorted.len() - 1)];
    let span = (hi - lo).max(1e-6);
    peaks.iter().map(|x| ((x - lo) / span).clamp(0.0, 1.0)).collect()
}
