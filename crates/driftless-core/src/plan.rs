//! A mux plan: which donor track, how to stretch it and where to place it on the target timeline.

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

/// One stretch of the target timeline fed from the (stretched) donor with a constant offset.
/// `target_time = donor_time / speed + offset`.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PlanSegment {
    /// Start on the target timeline (seconds); the segment runs until the next one starts.
    pub start: f64,
    pub offset: f64,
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
}

/// Donor codecs Matroska takes by stream copy.
pub const COPYABLE: &[&str] = &["aac", "ac3", "eac3", "dts", "truehd", "flac", "opus", "mp3", "vorbis", "mp2"];

/// How to choose the codec: `None` = automatic (copy when possible, else FLAC).
#[derive(Clone, Debug, Default)]
pub struct PlanOptions {
    /// Donor track to add (`None`: the first language the target lacks).
    pub dub_track: Option<usize>,
    /// Language (any ISO 639 form); `None`: donor tag, else guessed from the file name.
    pub language: Option<String>,
    pub title: Option<String>,
    pub output: Option<PathBuf>,
    /// One offset for the whole film even when steps were found.
    pub linear: bool,
    pub codec: Option<Codec>,
    pub bitrate: Option<String>,
    /// Output sample rate when re-encoding; `None` = 48 kHz, `Some(0)` = keep the donor's.
    pub sample_rate: Option<u32>,
    /// Make the new track the default audio track.
    pub default: bool,
    /// Manual adjustment added to every offset (seconds; positive delays the new track).
    pub nudge: f64,
    /// Leave gaps silent instead of filling them with the target's original audio.
    pub no_fill: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Plan {
    pub target: PathBuf,
    pub donor: PathBuf,
    /// Donor audio track to add (`0:a:N`).
    pub donor_track: usize,
    /// Target audio track used as the verification reference.
    pub target_ref_track: usize,
    pub speed: Speed,
    /// Offsets already include `nudge`.
    pub segments: Vec<PlanSegment>,
    /// ISO 639-2/B code for the new track.
    pub language: Option<String>,
    pub title: Option<String>,
    pub output: PathBuf,
    pub codec: Codec,
    /// Why this codec (shown to the user).
    pub codec_reason: String,
    pub bitrate: Option<String>,
    /// Output sample rate of a re-encoded track (ignored for copy).
    pub sample_rate: u32,
    pub default: bool,
    pub nudge: f64,
    /// Stretches without dub audio (already shifted by the nudge).
    pub gaps: Vec<crate::analyze::Gap>,
    /// Fill the gaps with the target's reference track (else silence).
    pub fill: bool,
    /// Gain applied to the filled original audio to match the dub's level.
    pub fill_gain_db: f64,
}

impl Plan {
    /// Map a target time to the stretched-donor time that plays there.
    pub fn offset_at(&self, target_time: f64) -> f64 {
        let mut off = self.segments.first().map(|s| s.offset).unwrap_or(0.0);
        for s in &self.segments {
            if s.start <= target_time {
                off = s.offset;
            }
        }
        off
    }

    /// Build the mux plan from an analysis.
    pub fn build(
        a: &crate::Analysis,
        target: &crate::MediaInfo,
        donor: &crate::MediaInfo,
        o: &PlanOptions,
    ) -> anyhow::Result<Plan> {
        use anyhow::{Context, bail};
        let dub = crate::analyze::pick_dub_track(target, donor, o.dub_track)?;
        let ds = &donor.audio[dub];
        let language = match &o.language {
            Some(l) => Some(crate::lang::normalize(l).with_context(|| format!("unknown language {l:?}"))?),
            None => ds
                .language
                .as_deref()
                .and_then(crate::lang::normalize)
                .or_else(|| crate::lang::guess_from_filename(&donor.path)),
        };
        let mut segments: Vec<PlanSegment> = if !o.linear && a.segments.len() > 1 {
            a.segments
                .iter()
                .enumerate()
                .map(|(i, s)| PlanSegment { start: if i == 0 { 0.0 } else { s.start }, offset: s.offset })
                .collect()
        } else {
            vec![PlanSegment { start: 0.0, offset: a.offset }]
        };
        for s in segments.iter_mut() {
            s.offset += o.nudge;
        }
        let mut gaps = a.gaps.clone();
        for g in gaps.iter_mut() {
            use crate::analyze::GapKind;
            // The nudge moves the dub, so its lead/tail/cut edges move with it.
            match g.kind {
                GapKind::Lead => g.end += o.nudge,
                GapKind::Tail => g.start += o.nudge,
                GapKind::Cut => {
                    g.start += o.nudge;
                    g.end += o.nudge;
                }
            }
            g.start = g.start.max(0.0);
        }
        gaps.retain(|g| g.end - g.start > crate::analyze::GAP_MIN);
        let fill = !o.no_fill && !gaps.is_empty();
        let copy_ok = a.speed.is_one() && segments.len() == 1 && segments[0].offset >= 0.0 && !fill;
        let copyable = COPYABLE.contains(&ds.codec.as_str());
        let (codec, codec_reason) = match o.codec {
            Some(Codec::Copy) if !copyable => bail!("{} audio cannot be stream-copied into Matroska", ds.codec),
            Some(Codec::Copy) if !copy_ok => {
                bail!(
                    "copy needs speed 1, one segment, a non-negative offset and no gap filling \
                     (--no-fill); use flac or another codec"
                )
            }
            Some(c) => (c, "chosen".to_string()),
            None if copy_ok && copyable => (Codec::Copy, "no stretch or splice needed: original packets kept".into()),
            None if !copyable => (Codec::Flac, format!("{} cannot be copied into Matroska", ds.codec)),
            None if !a.speed.is_one() => (Codec::Flac, "speed change needs re-encoding (lossless)".into()),
            None if segments.len() > 1 => (Codec::Flac, "splicing needs re-encoding (lossless)".into()),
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
        let output =
            o.output.clone().unwrap_or_else(|| crate::mux::default_output(&target.path, language.map(|l| l.bib)));
        Ok(Plan {
            target: target.path.clone(),
            donor: donor.path.clone(),
            donor_track: dub,
            target_ref_track: a.target.track,
            speed: a.speed,
            segments,
            language: language.map(|l| l.bib.to_string()),
            title: o.title.clone().or_else(|| language.map(|l| l.name.to_string())),
            output,
            codec,
            codec_reason,
            bitrate,
            sample_rate,
            default: o.default,
            nudge: o.nudge,
            gaps,
            fill,
            fill_gain_db: a.fill_gain_db,
        })
    }
}
