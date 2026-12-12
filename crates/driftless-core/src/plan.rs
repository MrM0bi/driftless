//! A mux plan: which target tracks to keep, and per donor how its timeline maps onto the target and
//! which of its audio and subtitle tracks are added.

use crate::Rational;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Playback speed applied to the donor audio. `exact` is set for the known film/video rate
/// conversions so the stretch can be done with integer sample rates.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Speed {
    pub factor: f64,
    pub exact: Option<Rational>,
}

impl Speed {
    pub const ONE: Speed = Speed { factor: 1.0, exact: Some(Rational::ONE) };

    pub fn exact(r: Rational) -> Self {
        Speed { factor: r.to_f64(), exact: Some(r) }
    }

    pub fn is_one(&self) -> bool {
        self.exact == Some(Rational::ONE) || (self.exact.is_none() && (self.factor - 1.0).abs() < 1e-9)
    }

    /// Human description, e.g. `1001/1000 (23.976 -> 24 fps)`.
    pub fn describe(&self) -> String {
        match self.exact {
            Some(r) => match known_label(r) {
                Some(l) => format!("{r} ({l})"),
                None => r.to_string(),
            },
            None => format!("{:.6} (measured)", self.factor),
        }
    }
}

/// Speed factors between the common film/video rates, with a label.
pub fn known_speeds() -> Vec<(Rational, &'static str)> {
    vec![
        (Rational::ONE, "same speed"),
        (Rational::new(1001, 1000), "23.976 -> 24 fps"),
        (Rational::new(1000, 1001), "24 -> 23.976 fps"),
        (Rational::new(25, 24), "24 -> 25 fps (PAL speed-up)"),
        (Rational::new(24, 25), "25 -> 24 fps (PAL slow-down)"),
        (Rational::new(25025, 24000), "23.976 -> 25 fps"),
        (Rational::new(24000, 25025), "25 -> 23.976 fps"),
    ]
}

fn known_label(r: Rational) -> Option<&'static str> {
    known_speeds().into_iter().find(|(k, _)| *k == r).map(|(_, l)| l)
}

/// One stretch of the target timeline fed from the (stretched) donor along an offset line.
/// `target_time = donor_time / speed + offset + drift * (target_time - start)`.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PlanSegment {
    /// Start on the target timeline (seconds); the segment runs until the next one starts.
    pub start: f64,
    /// Offset at `start`.
    pub offset: f64,
    /// Change of the offset per second of target time (0: constant).
    #[serde(default)]
    pub drift: f64,
}

impl PlanSegment {
    pub fn at(&self, t: f64) -> f64 {
        self.offset + self.drift * (t - self.start)
    }
}

/// Codec of the added track.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Codec {
    /// Stream-copy the donor packets (speed 1, one segment, non-negative offset).
    Copy,
    Flac,
    Aac,
    Ac3,
    Eac3,
    Opus,
}

impl Codec {
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s.to_ascii_lowercase().as_str() {
            "copy" => Codec::Copy,
            "flac" => Codec::Flac,
            "aac" => Codec::Aac,
            "ac3" => Codec::Ac3,
            "eac3" => Codec::Eac3,
            "opus" | "libopus" => Codec::Opus,
            _ => return None,
        })
    }

    /// ffmpeg encoder name (`None` for copy).
    pub fn encoder(self) -> Option<&'static str> {
        match self {
            Codec::Copy => None,
            Codec::Flac => Some("flac"),
            Codec::Aac => Some("aac"),
            Codec::Ac3 => Some("ac3"),
            Codec::Eac3 => Some("eac3"),
            Codec::Opus => Some("libopus"),
        }
    }

    /// Default bitrate for lossy codecs, ~96k per channel, capped like the formats require.
    pub fn default_bitrate(self, channels: u32) -> Option<String> {
        let per = 96 * channels.max(1);
        match self {
            Codec::Aac | Codec::Opus => Some(format!("{}k", per.min(512))),
            Codec::Ac3 => Some(format!("{}k", per.clamp(192, 640))),
            Codec::Eac3 => Some(format!("{}k", per.clamp(192, 1024))),
            _ => None,
        }
    }

    /// How the codec is called in the front ends.
    pub fn word(self) -> &'static str {
        match self {
            Codec::Copy => "copy",
            Codec::Flac => "FLAC",
            Codec::Aac => "AAC",
            Codec::Ac3 => "AC3",
            Codec::Eac3 => "E-AC3",
            Codec::Opus => "Opus",
        }
    }

    /// Expected bits per second of a track in this codec. Lossy codecs: the bitrate (`640k`).
    /// FLAC (`bits` 16 or 24), measured on a decoded stereo dub at 48 kHz: 16 bit 425 kbit/s
    /// (28 % of PCM), 24 bit 1055 kbit/s (46 %). Copy: the donor's own rate, when the file states it.
    pub fn estimated_bitrate(
        self,
        channels: u32,
        sample_rate: u32,
        bits: u32,
        bitrate: Option<&str>,
        donor_bit_rate: Option<u64>,
    ) -> Option<u64> {
        match self {
            Codec::Copy => donor_bit_rate,
            Codec::Flac => {
                let ratio = if bits > 16 { 0.46 } else { 0.28 };
                Some((sample_rate as f64 * bits as f64 * channels.max(1) as f64 * ratio) as u64)
            }
            c => bitrate
                .and_then(parse_bitrate)
                .or_else(|| c.default_bitrate(channels.min(6)).as_deref().and_then(parse_bitrate)),
        }
    }
}

/// `640k`, `1.5M` or `192000` in bits per second.
pub fn parse_bitrate(s: &str) -> Option<u64> {
    let s = s.trim();
    let (num, mul) = match s.char_indices().last()? {
        (i, 'k' | 'K') => (&s[..i], 1e3),
        (i, 'm' | 'M') => (&s[..i], 1e6),
        _ => (s, 1.0),
    };
    num.parse::<f64>().ok().filter(|v| *v > 0.0).map(|v| (v * mul) as u64)
}

/// Bit depth for a FLAC track made from a donor in `codec`: 16 for lossy sources (they hold
/// nothing below that, and 24-bit FLAC of a decoded dub is 2.5 times larger), 24 for lossless
/// ones (DTS too: it may be DTS-HD MA).
pub fn flac_bits(codec: &str) -> u32 {
    const LOSSLESS: &[&str] = &["flac", "truehd", "mlp", "alac", "wavpack", "tta", "dts", "ape"];
    if LOSSLESS.contains(&codec) || codec.starts_with("pcm_") { 24 } else { 16 }
}

/// Donor codecs Matroska takes by stream copy.
pub const COPYABLE: &[&str] = &["aac", "ac3", "eac3", "dts", "truehd", "flac", "opus", "mp3", "vorbis", "mp2"];

/// Which file a track comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    Target,
    /// Index into the donor list.
    Donor(usize),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Audio,
    Subtitle,
}

/// A track of one of the input files (`order` = position among that file's tracks of `kind`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct TrackId {
    pub source: Source,
    pub kind: Kind,
    pub order: usize,
}

impl TrackId {
    pub fn new(source: Source, kind: Kind, order: usize) -> Self {
        TrackId { source, kind, order }
    }

    /// Parse `T:a1`, `D2:s0` (donors counted from 1; case-insensitive).
    pub fn parse(s: &str) -> Option<Self> {
        let (src, rest) = s.trim().split_once(':')?;
        let source = match src.to_ascii_uppercase().as_str() {
            "T" => Source::Target,
            d => Source::Donor(d.strip_prefix('D')?.parse::<usize>().ok()?.checked_sub(1)?),
        };
        let mut c = rest.chars();
        let kind = match c.next()?.to_ascii_lowercase() {
            'a' => Kind::Audio,
            's' => Kind::Subtitle,
            _ => return None,
        };
        Some(TrackId { source, kind, order: c.as_str().parse().ok()? })
    }

    /// `T:a1`, `D1:s0` (donors counted from 1).
    pub fn label(&self) -> String {
        let src = match self.source {
            Source::Target => "T".to_string(),
            Source::Donor(i) => format!("D{}", i + 1),
        };
        format!("{src}:{}{}", if self.kind == Kind::Audio { 'a' } else { 's' }, self.order)
    }
}

/// Which muxer writes the output.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Muxer {
    Ffmpeg,
    Mkvmerge,
}

impl Muxer {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "ffmpeg" => Some(Muxer::Ffmpeg),
            "mkvmerge" => Some(Muxer::Mkvmerge),
            _ => None,
        }
    }
}

/// Which audio track gets the default flag.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DefaultAudio {
    /// Keep the target's flags.
    #[default]
    Keep,
    /// The first added audio track.
    FirstAdded,
    Track(TrackId),
}

/// Track order in [`DonorOptions::names`] meaning "every added track of this kind".
pub const ALL_TRACKS: usize = usize::MAX;

/// Language and title given by the user for one added track.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct TrackNames {
    pub language: Option<String>,
    pub title: Option<String>,
}

impl TrackNames {
    /// Trimmed, with empty values meaning "not given".
    pub fn cleaned(&self) -> TrackNames {
        let clean = |s: &Option<String>| s.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(String::from);
        TrackNames { language: clean(&self.language), title: clean(&self.title) }
    }

    pub fn is_empty(&self) -> bool {
        self.language.is_none() && self.title.is_none()
    }
}

/// Per-donor choices.
#[derive(Clone, Debug, Default)]
pub struct DonorOptions {
    /// Audio tracks to add (`None`: automatic, the first language the target lacks).
    pub audio: Option<Vec<usize>>,
    /// Subtitle tracks to add (retimed like the audio).
    pub subs: Vec<usize>,
    /// Language/title overrides per added track (`kind`, donor order or [`ALL_TRACKS`]).
    pub names: Vec<(Kind, usize, TrackNames)>,
    /// Manual adjustment added to every offset (seconds; positive delays the donor's tracks).
    pub nudge: f64,
    /// Extra adjustment per analysis segment (seconds, by segment index), on top of `nudge`.
    /// Ignored with `linear`.
    pub segment_nudges: Vec<f64>,
    /// One offset for the whole film even when steps were found.
    pub linear: bool,
}

/// Fixes and clean-ups applied when assembling the output.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MuxTweaks {
    /// ffmpeg `-max_interleave_delta 0`: wait for every stream instead of flushing after 10 s;
    /// fixes sparse or late streams (silent audio at stream joins). Applied automatically when
    /// ffmpeg warns that it forced the interleaving.
    pub strict_interleave: bool,
    /// Leave out the target's chapters.
    pub drop_chapters: bool,
    /// Leave out the target's attachments (fonts, cover images).
    pub drop_attachments: bool,
}

/// Job-level choices. `donors[i]` belongs to the i-th analysis passed to [`Plan::build`]; missing
/// entries mean defaults.
#[derive(Clone, Debug, Default)]
pub struct PlanOptions {
    pub output: Option<PathBuf>,
    /// Target audio tracks to keep (`None`: all).
    pub target_audio: Option<Vec<usize>>,
    /// Target subtitle tracks to keep (`None`: all).
    pub target_subs: Option<Vec<usize>>,
    pub donors: Vec<DonorOptions>,
    /// Codec for added audio: `None` = automatic (copy when possible, else FLAC).
    pub codec: Option<Codec>,
    pub bitrate: Option<String>,
    /// Output sample rate when re-encoding; `None` = 48 kHz, `Some(0)` = keep the donor's.
    pub sample_rate: Option<u32>,
    pub default_audio: DefaultAudio,
    /// Leave gaps silent instead of filling them with the target's original audio.
    pub no_fill: bool,
    /// `None`: mkvmerge when installed and the target is Matroska, else ffmpeg.
    pub muxer: Option<Muxer>,
    /// Whether mkvmerge was found (for the automatic choice).
    pub mkvmerge_available: bool,
    /// Language/title for kept target tracks (`kind`, target order).
    pub target_names: Vec<(Kind, usize, TrackNames)>,
    pub tweaks: MuxTweaks,
    /// Output order: these tracks first, per kind in the order given; every other output track
    /// follows in the default order (kept target tracks, then added ones by donor).
    pub order: Vec<TrackId>,
}

/// New language or title of a kept target track.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TargetRename {
    pub kind: Kind,
    /// Target order of the track.
    pub order: usize,
    /// ISO 639-2/B code.
    pub language: Option<String>,
    pub title: Option<String>,
}

/// An added audio track.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct NewAudio {
    /// Donor audio track (`0:a:N`).
    pub track: usize,
    /// ISO 639-2/B code.
    pub language: Option<String>,
    pub title: Option<String>,
    pub codec: Codec,
    /// Why this codec (shown to the user).
    pub codec_reason: String,
    pub bitrate: Option<String>,
    /// Output sample rate of a re-encoded track (ignored for copy).
    pub sample_rate: u32,
    pub channels: u32,
    pub default: bool,
    /// Bit depth of a FLAC track (16 or 24; ignored for other codecs).
    #[serde(default = "default_bits")]
    pub bits: u32,
    /// Expected bits per second (`None` when unknown: a copied track whose file states no rate).
    #[serde(default)]
    pub est_bitrate: Option<u64>,
}

fn default_bits() -> u32 {
    24
}

/// An added subtitle track, retimed onto the target timeline.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct NewSub {
    pub track: usize,
    pub codec: String,
    pub language: Option<String>,
    pub title: Option<String>,
    pub forced: bool,
}

/// How one donor's timeline maps onto the target, and what it contributes.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DonorPlan {
    pub donor: PathBuf,
    /// Target audio track the donor was measured against (verification reference).
    pub target_ref_track: usize,
    pub speed: Speed,
    /// Offsets already include `nudge` and `segment_nudges`.
    pub segments: Vec<PlanSegment>,
    pub nudge: f64,
    /// Extra nudge per segment (seconds; same length as `segments`).
    #[serde(default)]
    pub segment_nudges: Vec<f64>,
    /// Stretches without donor audio (already shifted by the nudge).
    pub gaps: Vec<crate::analyze::Gap>,
    /// Fill the gaps with the target's reference track (else silence).
    pub fill: bool,
    /// Gain applied to the filled original audio to match the dub's level.
    pub fill_gain_db: f64,
    pub audio: Vec<NewAudio>,
    pub subs: Vec<NewSub>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Plan {
    pub target: PathBuf,
    pub output: PathBuf,
    /// Target audio and subtitle tracks kept, in output order.
    pub target_audio: Vec<usize>,
    pub target_subs: Vec<usize>,
    pub donors: Vec<DonorPlan>,
    /// The default audio track (`None`: the target's flags are kept).
    pub default_audio: Option<TrackId>,
    pub muxer: Muxer,
    pub muxer_reason: String,
    /// Renamed kept target tracks.
    #[serde(default)]
    pub target_renames: Vec<TargetRename>,
    #[serde(default)]
    pub tweaks: MuxTweaks,
    /// Output order of the audio and of the subtitle tracks (empty: the default order).
    #[serde(default)]
    pub audio_order: Vec<TrackId>,
    #[serde(default)]
    pub sub_order: Vec<TrackId>,
}

impl DonorPlan {
    /// Offset at `target_time` (the segment playing there, its drift included).
    pub fn offset_at(&self, target_time: f64) -> f64 {
        let seg = self.segments.iter().rev().find(|s| s.start <= target_time).or(self.segments.first());
        seg.map(|s| s.at(target_time)).unwrap_or(0.0)
    }

    /// Piecewise map from donor time to target time, as `(donor_start, scale, offset)` runs:
    /// `target = donor * scale + offset` for donor times from `donor_start` on.
    pub fn donor_runs(&self) -> Vec<(f64, f64, f64)> {
        let s = self.speed.factor;
        let mut runs: Vec<(f64, f64, f64)> = Vec::new();
        for (i, seg) in self.segments.iter().enumerate() {
            let d = if i == 0 { f64::NEG_INFINITY } else { (seg.start - seg.offset) * s };
            // t = (d / s + offset - drift * start) / (1 - drift)
            let k = 1.0 - seg.drift;
            // Overlapping donor ranges (donor material played twice): the later segment wins
            // from where it starts.
            runs.retain(|r| r.0 < d);
            runs.push((d, 1.0 / (s * k), (seg.offset - seg.drift * seg.start) / k));
        }
        runs
    }

    /// Target time where donor time `d` plays.
    pub fn donor_to_target(&self, d: f64) -> f64 {
        let runs = self.donor_runs();
        let (scale, off) = runs
            .iter()
            .rev()
            .find(|r| d >= r.0)
            .or(runs.first())
            .map(|r| (r.1, r.2))
            .unwrap_or((1.0 / self.speed.factor, 0.0));
        d * scale + off
    }
}

impl Plan {
    /// Every added track in output order (audio first, then subtitles).
    pub fn new_tracks(&self) -> Vec<TrackId> {
        let mut v = self.order(Kind::Audio);
        v.extend(self.order(Kind::Subtitle));
        v.retain(|t| t.source != Source::Target);
        v
    }

    /// Output tracks of `kind` in the default order: kept target tracks, then added ones by donor.
    fn default_order(&self, kind: Kind) -> Vec<TrackId> {
        let (kept, added): (&[usize], Vec<Vec<usize>>) = match kind {
            Kind::Audio => {
                (&self.target_audio, self.donors.iter().map(|d| d.audio.iter().map(|a| a.track).collect()).collect())
            }
            Kind::Subtitle => {
                (&self.target_subs, self.donors.iter().map(|d| d.subs.iter().map(|s| s.track).collect()).collect())
            }
        };
        let mut v: Vec<TrackId> = kept.iter().map(|&k| TrackId::new(Source::Target, kind, k)).collect();
        for (i, tracks) in added.iter().enumerate() {
            v.extend(tracks.iter().map(|&t| TrackId::new(Source::Donor(i), kind, t)));
        }
        v
    }

    /// Output tracks of `kind` in output order.
    pub fn order(&self, kind: Kind) -> Vec<TrackId> {
        let set = if kind == Kind::Audio { &self.audio_order } else { &self.sub_order };
        if set.is_empty() { self.default_order(kind) } else { set.clone() }
    }

    /// Position of a track among the output tracks of its kind.
    pub fn output_index(&self, t: TrackId) -> Option<usize> {
        self.order(t.kind).iter().position(|&x| x == t)
    }

    /// Whether output track `n` of `kind` is an added one (not from the target).
    pub fn is_added(&self, kind: Kind, n: usize) -> bool {
        self.order(kind).get(n).is_some_and(|t| t.source != Source::Target)
    }

    /// Output audio index of an added audio track.
    pub fn output_audio_index(&self, donor: usize, track: usize) -> Option<usize> {
        self.output_index(TrackId::new(Source::Donor(donor), Kind::Audio, track))
    }

    /// Whether the output order differs from the default one.
    pub fn reordered(&self) -> bool {
        [Kind::Audio, Kind::Subtitle].iter().any(|&k| self.order(k) != self.default_order(k))
    }

    pub fn audio_count(&self) -> usize {
        self.target_audio.len() + self.donors.iter().map(|d| d.audio.len()).sum::<usize>()
    }

    pub fn sub_count(&self) -> usize {
        self.target_subs.len() + self.donors.iter().map(|d| d.subs.len()).sum::<usize>()
    }

    pub fn inputs(&self) -> Vec<&std::path::Path> {
        let mut v = vec![self.target.as_path()];
        v.extend(self.donors.iter().map(|d| d.donor.as_path()));
        v
    }

    /// Build the plan from one analysis per donor.
    /// Expected size of the added audio tracks over `duration` seconds (`None` when a rate is unknown).
    pub fn added_audio_bytes(&self, duration: f64) -> Option<u64> {
        self.donors
            .iter()
            .flat_map(|d| &d.audio)
            .map(|a| a.est_bitrate.map(|b| (b as f64 * duration / 8.0) as u64))
            .sum()
    }

    pub fn build(
        target: &crate::MediaInfo,
        donors: &[(&crate::Analysis, &crate::MediaInfo)],
        o: &PlanOptions,
    ) -> anyhow::Result<Plan> {
        use anyhow::bail;
        if donors.is_empty() {
            bail!("no donor");
        }
        let target_audio = pick_list(o.target_audio.as_deref(), target.audio.len(), "target audio")?;
        let target_subs = pick_list(o.target_subs.as_deref(), target.subtitles.len(), "target subtitle")?;
        let mut plans = Vec::new();
        for (i, (a, d)) in donors.iter().enumerate() {
            let def = DonorOptions::default();
            let dopt = o.donors.get(i).unwrap_or(&def);
            plans.push(donor_plan(i, a, target, d, dopt, o)?);
        }
        if plans.iter().all(|p| p.audio.is_empty() && p.subs.is_empty()) {
            bail!("nothing to add: choose at least one donor audio or subtitle track");
        }
        let default_audio = match o.default_audio {
            DefaultAudio::Keep => None,
            DefaultAudio::FirstAdded => plans
                .iter()
                .enumerate()
                .find_map(|(i, p)| p.audio.first().map(|a| TrackId::new(Source::Donor(i), Kind::Audio, a.track))),
            DefaultAudio::Track(t) => Some(t),
        };
        if let Some(t) = default_audio {
            let ok = match t.source {
                Source::Target => target_audio.contains(&t.order),
                Source::Donor(i) => plans.get(i).is_some_and(|p| p.audio.iter().any(|a| a.track == t.order)),
            };
            if t.kind != Kind::Audio || !ok {
                bail!("default track {} is not an audio track of the output", t.label());
            }
        }
        for (i, p) in plans.iter_mut().enumerate() {
            for a in p.audio.iter_mut() {
                a.default = default_audio == Some(TrackId::new(Source::Donor(i), Kind::Audio, a.track));
            }
        }
        let (muxer, muxer_reason) = match o.muxer {
            Some(Muxer::Mkvmerge) if !o.mkvmerge_available => bail!("mkvmerge not found"),
            Some(m) => (m, "chosen".to_string()),
            None if o.mkvmerge_available && target.is_matroska() => {
                (Muxer::Mkvmerge, "installed, Matroska target".to_string())
            }
            None if o.mkvmerge_available => (Muxer::Ffmpeg, "target is not Matroska".to_string()),
            None => (Muxer::Ffmpeg, "mkvmerge not installed".to_string()),
        };
        let mut langs: Vec<&str> = Vec::new();
        for p in &plans {
            for l in p.audio.iter().filter_map(|a| a.language.as_deref()) {
                if !langs.contains(&l) {
                    langs.push(l);
                }
            }
        }
        if langs.is_empty() {
            for l in plans.iter().flat_map(|p| p.subs.iter().filter_map(|s| s.language.as_deref())) {
                if !langs.contains(&l) {
                    langs.push(l);
                }
            }
        }
        let output = o.output.clone().unwrap_or_else(|| crate::mux::default_output(&target.path, &langs));
        let mut plan = Plan {
            target: target.path.clone(),
            output,
            target_audio,
            target_subs,
            donors: plans,
            default_audio,
            muxer,
            muxer_reason,
            target_renames: target_renames(target, &o.target_names)?,
            tweaks: o.tweaks.clone(),
            audio_order: vec![],
            sub_order: vec![],
        };
        plan.set_order(&o.order)?;
        Ok(plan)
    }

    /// Put `first` at the front of the output order, per kind; the other tracks follow in the
    /// default order.
    pub fn set_order(&mut self, first: &[TrackId]) -> anyhow::Result<()> {
        if let Some(t) = first.iter().find(|t| !self.default_order(t.kind).contains(t)) {
            anyhow::bail!("cannot order {}: it is not a track of the output", t.label());
        }
        for kind in [Kind::Audio, Kind::Subtitle] {
            let mut v: Vec<TrackId> = Vec::new();
            for t in first.iter().filter(|t| t.kind == kind) {
                if !v.contains(t) {
                    v.push(*t);
                }
            }
            v.extend(self.default_order(kind).into_iter().filter(|t| !first.contains(t)));
            match kind {
                Kind::Audio => self.audio_order = v,
                Kind::Subtitle => self.sub_order = v,
            }
        }
        Ok(())
    }
}

/// Parse a track list: `all` (`None`), `none`, or comma-separated indices.
pub fn parse_list(s: &str) -> Option<Option<Vec<usize>>> {
    match s.trim() {
        "all" => Some(None),
        "none" | "" => Some(Some(vec![])),
        l => l.split(',').map(|x| x.trim().parse().ok()).collect::<Option<Vec<usize>>>().map(Some),
    }
}

fn target_renames(target: &crate::MediaInfo, names: &[(Kind, usize, TrackNames)]) -> anyhow::Result<Vec<TargetRename>> {
    let mut v = Vec::new();
    for (kind, order, n) in names {
        if n.language.is_none() && n.title.is_none() {
            continue;
        }
        let exists = match kind {
            Kind::Audio => *order < target.audio.len(),
            Kind::Subtitle => *order < target.subtitles.len(),
        };
        if !exists {
            anyhow::bail!("target has no {:?} track {order}", kind);
        }
        let lang = match &n.language {
            Some(l) => {
                Some(language(Some(l), None, &target.path)?.map(|l| l.bib.to_string()).unwrap_or_else(|| "und".into()))
            }
            None => None,
        };
        v.push(TargetRename { kind: *kind, order: *order, language: lang, title: n.title.clone() });
    }
    Ok(v)
}

/// `None` = all of `n`; else checked and deduplicated, in file order.
fn pick_list(list: Option<&[usize]>, n: usize, what: &str) -> anyhow::Result<Vec<usize>> {
    match list {
        None => Ok((0..n).collect()),
        Some(l) => {
            if let Some(bad) = l.iter().find(|&&i| i >= n) {
                anyhow::bail!("{what} track {bad} does not exist ({n} present)");
            }
            Ok((0..n).filter(|i| l.contains(i)).collect())
        }
    }
}

pub(crate) fn names_for(dopt: &DonorOptions, kind: Kind, track: usize) -> TrackNames {
    let find = |t: usize| dopt.names.iter().find(|(k, x, _)| *k == kind && *x == t).map(|x| x.2.clone());
    let (one, all) = (find(track).unwrap_or_default(), find(ALL_TRACKS).unwrap_or_default());
    TrackNames { language: one.language.or(all.language), title: one.title.or(all.title) }
}

/// Resolve language: explicit, else the track's tag, else guessed from the file name.
fn language(
    explicit: Option<&str>,
    tag: Option<&str>,
    path: &std::path::Path,
) -> anyhow::Result<Option<&'static crate::lang::Lang>> {
    use anyhow::Context;
    Ok(match explicit {
        // Explicitly undetermined: no guessing from tags or the file name.
        Some(l) if l.trim().eq_ignore_ascii_case("und") => None,
        Some(l) => Some(crate::lang::normalize(l).with_context(|| format!("unknown language {l:?}"))?),
        None => tag.and_then(crate::lang::normalize).or_else(|| crate::lang::guess_from_filename(path)),
    })
}

fn donor_plan(
    i: usize,
    a: &crate::Analysis,
    target: &crate::MediaInfo,
    donor: &crate::MediaInfo,
    dopt: &DonorOptions,
    o: &PlanOptions,
) -> anyhow::Result<DonorPlan> {
    use anyhow::bail;
    let mut segments: Vec<PlanSegment> =
        if !dopt.linear && (a.segments.len() > 1 || a.segments.iter().any(|s| s.drift != 0.0)) {
            a.segments
                .iter()
                .enumerate()
                .map(|(i, s)| {
                    // The first segment starts at 0 (its line extended back).
                    let start = if i == 0 { 0.0 } else { s.start };
                    PlanSegment { start, offset: s.at(start), drift: s.drift }
                })
                .collect()
        } else {
            vec![PlanSegment { start: 0.0, offset: a.offset, drift: 0.0 }]
        };
    let mut segment_nudges = vec![0.0; segments.len()];
    if segments.len() > 1 {
        for (k, n) in dopt.segment_nudges.iter().enumerate().take(segments.len()) {
            segment_nudges[k] = *n;
        }
    }
    for (s, extra) in segments.iter_mut().zip(&segment_nudges) {
        s.offset += dopt.nudge + extra;
    }
    let mut gaps = a.gaps.clone();
    for g in gaps.iter_mut() {
        use crate::analyze::GapKind;
        // The nudge moves the dub, so its lead/tail/cut edges move with it.
        match g.kind {
            GapKind::Lead => g.end += dopt.nudge,
            GapKind::Tail => g.start += dopt.nudge,
            GapKind::Cut => {
                g.start += dopt.nudge;
                g.end += dopt.nudge;
            }
        }
        g.start = g.start.max(0.0);
    }
    gaps.retain(|g| g.end - g.start > crate::analyze::GAP_MIN);
    let fill = !o.no_fill && !gaps.is_empty();
    let drifts = segments.iter().any(|s| s.drift != 0.0);
    let copy_ok = a.speed.is_one() && segments.len() == 1 && !drifts && segments[0].offset >= 0.0 && !fill;

    let audio_tracks = match &dopt.audio {
        Some(l) => pick_list(Some(l), donor.audio.len(), &format!("donor {} audio", i + 1))?,
        None => vec![crate::analyze::pick_dub_track(target, donor, None)?],
    };
    let mut audio = Vec::new();
    for t in audio_tracks {
        let ds = &donor.audio[t];
        let names = names_for(dopt, Kind::Audio, t);
        let lang = language(names.language.as_deref(), ds.language.as_deref(), &donor.path)?;
        let copyable = COPYABLE.contains(&ds.codec.as_str());
        let (codec, codec_reason) = match o.codec {
            Some(Codec::Copy) if !copyable => bail!("{} audio cannot be stream-copied into Matroska", ds.codec),
            Some(Codec::Copy) if !copy_ok => {
                bail!(
                    "copy needs speed 1, one segment without drift, a non-negative offset and no \
                     gap filling (--no-fill); use flac or another codec"
                )
            }
            Some(c) => (c, "chosen".to_string()),
            None if copy_ok && copyable => (Codec::Copy, "no stretch or splice needed: original packets kept".into()),
            None if !copyable => (Codec::Flac, format!("{} cannot be copied into Matroska", ds.codec)),
            None if !a.speed.is_one() => (Codec::Flac, "speed change needs re-encoding (lossless)".into()),
            None if segments.len() > 1 => (Codec::Flac, "splicing needs re-encoding (lossless)".into()),
            None if drifts => (Codec::Flac, "following the drift needs re-encoding (lossless)".into()),
            None if fill => (Codec::Flac, "filling gaps with the original audio needs re-encoding (lossless)".into()),
            None => (Codec::Flac, "negative offset trims the start; re-encoded for a sample-exact cut".into()),
        };
        let sample_rate = match (codec, o.sample_rate) {
            (Codec::Opus, _) | (_, None) => 48_000,
            (_, Some(0)) => ds.sample_rate,
            (Codec::Ac3 | Codec::Eac3, Some(r)) if ![32_000, 44_100, 48_000].contains(&r) => {
                bail!("AC3/E-AC3 only take 32, 44.1 or 48 kHz")
            }
            (_, Some(r)) => r,
        };
        let bitrate = o.bitrate.clone().or_else(|| codec.default_bitrate(ds.channels.min(6)));
        let bits = flac_bits(&ds.codec);
        let est_bitrate = codec.estimated_bitrate(ds.channels, sample_rate, bits, bitrate.as_deref(), ds.bit_rate);
        audio.push(NewAudio {
            track: t,
            language: lang.map(|l| l.bib.to_string()),
            title: names.title.or_else(|| ds.title.clone()).or_else(|| lang.map(|l| l.name.to_string())),
            codec,
            codec_reason,
            bitrate,
            sample_rate,
            channels: ds.channels,
            default: false,
            bits,
            est_bitrate,
        });
    }
    let mut subs = Vec::new();
    for t in pick_list(Some(&dopt.subs), donor.subtitles.len(), &format!("donor {} subtitle", i + 1))? {
        let ss = &donor.subtitles[t];
        let names = names_for(dopt, Kind::Subtitle, t);
        let lang = language(names.language.as_deref(), ss.language.as_deref(), &donor.path)?;
        subs.push(NewSub {
            track: t,
            codec: ss.codec.clone(),
            language: lang.map(|l| l.bib.to_string()),
            title: names.title.or_else(|| ss.title.clone()),
            forced: ss.forced,
        });
    }
    Ok(DonorPlan {
        donor: donor.path.clone(),
        target_ref_track: a.target.track,
        speed: a.speed,
        segments,
        nudge: dopt.nudge,
        segment_nudges,
        gaps,
        fill,
        fill_gain_db: a.fill_gain_db,
        audio,
        subs,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn estimates_track_rates() {
        assert_eq!(parse_bitrate("640k"), Some(640_000));
        assert_eq!(parse_bitrate("1.5M"), Some(1_500_000));
        assert_eq!(parse_bitrate("192000"), Some(192_000));
        assert_eq!(parse_bitrate("k"), None);
        // FLAC of a 48 kHz stereo dub, measured: 1055 kbit/s at 24 bit, 425 kbit/s at 16 bit.
        let f24 = Codec::Flac.estimated_bitrate(2, 48_000, 24, None, None).unwrap();
        assert!((1_000_000..1_100_000).contains(&f24), "{f24}");
        let f16 = Codec::Flac.estimated_bitrate(2, 48_000, 16, None, None).unwrap();
        assert!((400_000..450_000).contains(&f16), "{f16}");
        assert_eq!(Codec::Eac3.estimated_bitrate(6, 48_000, 16, Some("640k"), None), Some(640_000));
        assert_eq!(Codec::Ac3.estimated_bitrate(2, 48_000, 16, None, None), Some(192_000));
        assert_eq!(Codec::Copy.estimated_bitrate(2, 48_000, 16, None, Some(236_203)), Some(236_203));
        assert_eq!(Codec::Copy.estimated_bitrate(2, 48_000, 16, None, None), None);
        assert_eq!(flac_bits("aac"), 16);
        assert_eq!(flac_bits("eac3"), 16);
        assert_eq!(flac_bits("truehd"), 24);
        assert_eq!(flac_bits("pcm_s24le"), 24);
    }

    fn plan_with(target_audio: Vec<usize>, target_subs: Vec<usize>, donors: Vec<(Vec<usize>, Vec<usize>)>) -> Plan {
        let audio = |t: usize| NewAudio {
            track: t,
            language: None,
            title: None,
            codec: Codec::Flac,
            codec_reason: String::new(),
            bitrate: None,
            sample_rate: 48_000,
            channels: 2,
            default: false,
            bits: 16,
            est_bitrate: None,
        };
        let sub = |t: usize| NewSub { track: t, codec: "subrip".into(), language: None, title: None, forced: false };
        Plan {
            target: "t.mkv".into(),
            output: "o.mkv".into(),
            target_audio,
            target_subs,
            donors: donors
                .into_iter()
                .map(|(a, s)| DonorPlan {
                    donor: "d.mkv".into(),
                    target_ref_track: 0,
                    speed: Speed::ONE,
                    segments: vec![PlanSegment { start: 0.0, offset: 0.0, drift: 0.0 }],
                    nudge: 0.0,
                    segment_nudges: vec![0.0],
                    gaps: vec![],
                    fill: false,
                    fill_gain_db: 0.0,
                    audio: a.into_iter().map(audio).collect(),
                    subs: s.into_iter().map(sub).collect(),
                })
                .collect(),
            default_audio: None,
            muxer: Muxer::Ffmpeg,
            muxer_reason: String::new(),
            target_renames: vec![],
            tweaks: MuxTweaks::default(),
            audio_order: vec![],
            sub_order: vec![],
        }
    }

    #[test]
    fn orders_output_tracks() {
        let id = |s: &str| TrackId::parse(s).unwrap();
        let labels = |v: Vec<TrackId>| v.iter().map(|t| t.label()).collect::<Vec<_>>().join(",");
        let mut p = plan_with(vec![0, 2], vec![1], vec![(vec![1], vec![0]), (vec![0], vec![])]);
        // Default: kept target tracks, then added ones by donor.
        assert_eq!(labels(p.order(Kind::Audio)), "T:a0,T:a2,D1:a1,D2:a0");
        assert_eq!(labels(p.order(Kind::Subtitle)), "T:s1,D1:s0");
        assert!(!p.reordered());
        assert_eq!(p.output_audio_index(1, 0), Some(3));
        // Listed tracks first, per kind; the rest keep their default order.
        p.set_order(&[id("D2:a0"), id("D1:s0"), id("T:a2")]).unwrap();
        assert_eq!(labels(p.order(Kind::Audio)), "D2:a0,T:a2,T:a0,D1:a1");
        assert_eq!(labels(p.order(Kind::Subtitle)), "D1:s0,T:s1");
        assert!(p.reordered());
        assert_eq!(p.output_audio_index(1, 0), Some(0));
        assert_eq!(p.output_index(id("T:a0")), Some(2));
        assert_eq!(labels(p.new_tracks()), "D2:a0,D1:a1,D1:s0");
        // A track that is not in the output cannot be ordered.
        assert!(p.set_order(&[id("T:a1")]).is_err());
        assert!(p.set_order(&[id("D3:a0")]).is_err());
        // Verification looks for the added tracks where the order put them.
        let e = crate::verify::Expected::from_plan(&p);
        assert_eq!(e.new_audio.iter().map(|a| a.output_track).collect::<Vec<_>>(), [3, 0]);
        assert_eq!(e.new_subs.iter().map(|s| s.0).collect::<Vec<_>>(), [0]);
        assert!(p.is_added(Kind::Audio, 0) && !p.is_added(Kind::Audio, 1));
    }

    #[test]
    fn parses_track_ids_and_lists() {
        assert_eq!(TrackId::parse("T:a1"), Some(TrackId::new(Source::Target, Kind::Audio, 1)));
        assert_eq!(TrackId::parse("d2:S0"), Some(TrackId::new(Source::Donor(1), Kind::Subtitle, 0)));
        assert_eq!(TrackId::parse("D0:a0"), None);
        assert_eq!(TrackId::parse("D1:v0"), None);
        assert_eq!(TrackId::new(Source::Donor(0), Kind::Audio, 3).label(), "D1:a3");
        assert_eq!(parse_list("all"), Some(None));
        assert_eq!(parse_list("none"), Some(Some(vec![])));
        assert_eq!(parse_list("0, 2"), Some(Some(vec![0, 2])));
        assert_eq!(parse_list("x"), None);
    }
}
