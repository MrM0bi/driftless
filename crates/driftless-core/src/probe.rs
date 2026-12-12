//! ffprobe wrapper: streams, frame rates, durations and languages.

use crate::{Rational, Tools, lang, tools::run_capture};
use anyhow::{Context, Result, bail};
use serde::Serialize;
use serde_json::Value;
use std::path::{Path, PathBuf};

/// File extensions the pickers offer (containers and raw audio ffmpeg reads).
pub const MEDIA_EXTENSIONS: &[&str] = &[
    "mkv", "mp4", "m4v", "mov", "avi", "ts", "m2ts", "mts", "webm", "vob", "mpg", "mpeg", "wmv", "mka", "m4a", "mp3",
    "aac", "ac3", "eac3", "ec3", "dts", "thd", "flac", "wav", "opus", "ogg", "mp2",
];

#[derive(Clone, Debug, Serialize)]
pub struct MediaInfo {
    pub path: PathBuf,
    pub format: String,
    pub duration: f64,
    pub video: Option<VideoStream>,
    pub audio: Vec<AudioStream>,
    pub subtitles: Vec<SubtitleStream>,
    /// Global indices of embedded cover images (dropped when muxing).
    pub attached_pics: Vec<usize>,
}

#[derive(Clone, Debug, Serialize)]
pub struct VideoStream {
    pub index: usize,
    pub codec: String,
    pub fps: Option<Rational>,
    pub width: u32,
    pub height: u32,
}

#[derive(Clone, Debug, Serialize)]
pub struct AudioStream {
    /// Global stream index in the file.
    pub index: usize,
    /// Position among the audio streams (`0:a:N` in ffmpeg terms).
    pub order: usize,
    pub codec: String,
    pub channels: u32,
    pub channel_layout: Option<String>,
    pub sample_rate: u32,
    /// Normalised ISO 639-2/B code, `None` when missing or `und`.
    pub language: Option<String>,
    pub title: Option<String>,
    pub default: bool,
    /// Bits per second, from the stream or Matroska's `BPS` statistics tag (`None` when unknown).
    pub bit_rate: Option<u64>,
    /// Encoder priming the file signals (samples; ffprobe's `initial_padding`).
    pub initial_padding: u32,
    /// Priming samples the installed ffmpeg leaves at the start of the decoded sound although a
    /// player drops them (Matroska with ffmpeg 8 and older); every decode trims them, so analysis,
    /// rendering and verification hear the file as a player does, whatever the ffmpeg version.
    pub priming: u32,
}

#[derive(Clone, Debug, Serialize)]
pub struct SubtitleStream {
    pub index: usize,
    /// Position among the subtitle streams (`0:s:N`).
    pub order: usize,
    pub codec: String,
    pub language: Option<String>,
    pub title: Option<String>,
    pub default: bool,
    pub forced: bool,
}

impl SubtitleStream {
    /// Text subtitles (can be converted and retimed as text).
    pub fn is_text(&self) -> bool {
        matches!(self.codec.as_str(), "subrip" | "srt" | "ass" | "ssa" | "mov_text" | "webvtt" | "text")
    }

    pub fn describe(&self) -> String {
        format!(
            "#{} {} [{}]{}{}",
            self.order,
            self.codec,
            self.language.as_deref().unwrap_or("und"),
            if self.forced { " forced" } else { "" },
            self.title.as_deref().map(|t| format!(" \"{t}\"")).unwrap_or_default()
        )
    }
}

impl MediaInfo {
    pub fn fps(&self) -> Option<Rational> {
        self.video.as_ref().and_then(|v| v.fps)
    }

    pub fn is_matroska(&self) -> bool {
        self.format.contains("matroska")
    }

    pub fn name(&self) -> String {
        self.path.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
    }
}

impl AudioStream {
    pub fn describe(&self) -> String {
        format!(
            "#{} {} {}ch {} Hz [{}]{}",
            self.order,
            self.codec,
            self.channels,
            self.sample_rate,
            self.language.as_deref().unwrap_or("und"),
            self.title.as_deref().map(|t| format!(" \"{t}\"")).unwrap_or_default()
        )
    }
}

pub fn probe(tools: &Tools, path: &Path) -> Result<MediaInfo> {
    if !path.is_file() {
        bail!("{} does not exist or is not a file", path.display());
    }
    let mut cmd = tools.ffprobe();
    cmd.args(["-v", "error", "-print_format", "json", "-show_format", "-show_streams"]).arg(path);
    let out = run_capture(&mut cmd)?;
    let v: Value = serde_json::from_slice(&out).context("ffprobe returned invalid JSON")?;
    let mut info = parse(path, &v)?;
    if info.format.contains("matroska") {
        for a in info.audio.iter_mut().filter(|a| a.initial_padding > 0) {
            if tools.keeps_matroska_priming() {
                a.priming = a.initial_padding;
            }
        }
    }
    Ok(info)
}

fn s(v: &Value, k: &str) -> Option<String> {
    v.get(k).and_then(|x| x.as_str()).map(str::to_string)
}

fn num(v: &Value, k: &str) -> Option<f64> {
    match v.get(k)? {
        Value::String(s) => s.parse().ok(),
        Value::Number(n) => n.as_f64(),
        _ => None,
    }
}

fn parse(path: &Path, v: &Value) -> Result<MediaInfo> {
    let format = v.get("format").context("ffprobe: no format section")?;
    let mut info = MediaInfo {
        path: path.to_path_buf(),
        format: s(format, "format_name").unwrap_or_default(),
        duration: num(format, "duration").unwrap_or(0.0),
        video: None,
        audio: vec![],
        subtitles: vec![],
        attached_pics: vec![],
    };
    let streams = v.get("streams").and_then(|x| x.as_array()).cloned().unwrap_or_default();
    for st in &streams {
        let index = num(st, "index").unwrap_or(0.0) as usize;
        let codec = s(st, "codec_name").unwrap_or_default();
        let tags = st.get("tags").cloned().unwrap_or(Value::Null);
        let disp = st.get("disposition").cloned().unwrap_or(Value::Null);
        let is_flag = |k: &str| disp.get(k).and_then(|x| x.as_i64()) == Some(1);
        if is_flag("attached_pic") {
            info.attached_pics.push(index);
            continue;
        }
        match s(st, "codec_type").as_deref() {
            Some("video") if info.video.is_none() => {
                let fps = s(st, "r_frame_rate")
                    .and_then(|r| Rational::parse(&r))
                    .or_else(|| s(st, "avg_frame_rate").and_then(|r| Rational::parse(&r)));
                info.video = Some(VideoStream {
                    index,
                    codec,
                    fps,
                    width: num(st, "width").unwrap_or(0.0) as u32,
                    height: num(st, "height").unwrap_or(0.0) as u32,
                });
            }
            Some("audio") => {
                let order = info.audio.len();
                info.audio.push(AudioStream {
                    index,
                    order,
                    codec,
                    channels: num(st, "channels").unwrap_or(2.0) as u32,
                    channel_layout: s(st, "channel_layout"),
                    sample_rate: num(st, "sample_rate").unwrap_or(48000.0) as u32,
                    language: s(&tags, "language").and_then(|c| lang::normalize(&c)).map(|l| l.bib.to_string()),
                    title: s(&tags, "title"),
                    default: is_flag("default"),
                    bit_rate: ["bit_rate"]
                        .iter()
                        .filter_map(|k| num(st, k))
                        .chain(["BPS", "BPS-eng"].iter().filter_map(|k| num(&tags, k)))
                        .find(|b| *b > 0.0)
                        .map(|b| b as u64),
                    initial_padding: num(st, "initial_padding").unwrap_or(0.0).max(0.0) as u32,
                    priming: 0,
                });
            }
            Some("subtitle") => {
                let order = info.subtitles.len();
                info.subtitles.push(SubtitleStream {
                    index,
                    order,
                    codec,
                    language: s(&tags, "language").and_then(|c| lang::normalize(&c)).map(|l| l.bib.to_string()),
                    title: s(&tags, "title"),
                    default: is_flag("default"),
                    forced: is_flag("forced"),
                });
            }
            _ => {}
        }
    }
    Ok(info)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_ffprobe_json() {
        let v: Value = serde_json::from_str(
            r#"{"format":{"format_name":"matroska,webm","duration":"6106.72"},
            "streams":[
              {"index":0,"codec_type":"video","codec_name":"hevc","r_frame_rate":"24000/1001","width":3840,"height":2160},
              {"index":1,"codec_type":"audio","codec_name":"eac3","channels":6,"sample_rate":"48000",
               "channel_layout":"5.1(side)","tags":{"language":"deu","BPS-eng":"640000"},"disposition":{"default":1}},
              {"index":3,"codec_type":"audio","codec_name":"aac","channels":2,"bit_rate":"236203"},
              {"index":2,"codec_type":"subtitle","codec_name":"subrip"}]}"#,
        )
        .unwrap();
        let m = parse(Path::new("x.mkv"), &v).unwrap();
        assert_eq!(m.fps(), Some(Rational::new(24000, 1001)));
        assert_eq!(m.audio[0].language.as_deref(), Some("ger"));
        assert!(m.audio[0].default);
        assert_eq!(m.audio[0].bit_rate, Some(640_000));
        assert_eq!(m.audio[1].bit_rate, Some(236_203));
        assert_eq!(m.subtitles.len(), 1);
    }
}
