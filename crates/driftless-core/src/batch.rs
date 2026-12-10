//! Batch pairing: match target files with donor files from one or more folders, by episode key
//! (`S01E02`, `1x02`) or, for films, by a normalised title.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// One target with its donors (one per donor folder, in folder order).
#[derive(Clone, Debug, PartialEq)]
pub struct Pair {
    pub key: String,
    pub target: PathBuf,
    pub donors: Vec<PathBuf>,
}

/// Why a target got no pair.
#[derive(Clone, Debug, PartialEq)]
pub struct Unpaired {
    pub target: PathBuf,
    pub reason: String,
}

/// `S01E02` / `s1e2` / `1x02` → `S01E02`.
pub fn episode_key(name: &str) -> Option<String> {
    let b = name.as_bytes();
    let digits = |mut i: usize, max: usize| -> (usize, usize) {
        let start = i;
        while i < b.len() && b[i].is_ascii_digit() && i - start < max {
            i += 1;
        }
        (start, i)
    };
    for i in 0..b.len() {
        let boundary = i == 0 || !b[i - 1].is_ascii_alphanumeric();
        if !boundary {
            continue;
        }
        // SxxEyy
        if b[i].eq_ignore_ascii_case(&b's') {
            let (s0, s1) = digits(i + 1, 3);
            if s1 > s0 && s1 < b.len() && b[s1].eq_ignore_ascii_case(&b'e') {
                let (e0, e1) = digits(s1 + 1, 4);
                if e1 > e0 {
                    let s: u32 = name[s0..s1].parse().ok()?;
                    let e: u32 = name[e0..e1].parse().ok()?;
                    return Some(format!("S{s:02}E{e:02}"));
                }
            }
        }
        // 1x02
        if b[i].is_ascii_digit() {
            let (s0, s1) = digits(i, 2);
            if s1 < b.len() && b[s1] == b'x' {
                let (e0, e1) = digits(s1 + 1, 3);
                let end_ok = e1 == b.len() || !b[e1].is_ascii_alphanumeric();
                if e1 > e0 + 1 && end_ok {
                    let s: u32 = name[s0..s1].parse().ok()?;
                    let e: u32 = name[e0..e1].parse().ok()?;
                    return Some(format!("S{s:02}E{e:02}"));
                }
            }
        }
    }
    None
}

/// Release tags that differ between releases of the same film and say nothing about the title.
const NOISE: &[&str] = &[
    "2160p", "1080p", "720p", "576p", "480p", "4k", "uhd", "hdr", "hdr10", "dv", "sdr", "webdl", "web", "webrip",
    "bluray", "bdrip", "brrip", "remux", "dvdrip", "hdtv", "x264", "x265", "h264", "h265", "hevc", "avc", "aac", "ac3",
    "eac3", "dts", "truehd", "atmos", "ddp", "dd", "multi", "dl", "dual", "german", "english", "french", "spanish",
    "italian", "en", "de", "fr", "es", "it", "eng", "ger", "deu", "fre", "fra", "spa", "ita", "proper", "repack",
    "extended", "internal",
];

/// Film key: lowercase words of the file stem without year, release tags and language codes.
pub fn title_key(path: &Path) -> String {
    let stem = path.file_stem().map(|s| s.to_string_lossy().to_lowercase()).unwrap_or_default();
    stem.split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .filter(|w| !NOISE.contains(w))
        .filter(|w| !(w.len() == 4 && w.starts_with(['1', '2']) && w.chars().all(|c| c.is_ascii_digit())))
        .collect::<Vec<_>>()
        .join(" ")
}

fn key(path: &Path) -> String {
    let name = path.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    episode_key(&name).unwrap_or_else(|| title_key(path))
}

/// Media files directly in `dir`, sorted, without hidden files (partial outputs).
pub fn media_files(dir: &Path) -> std::io::Result<Vec<PathBuf>> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir)?
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.is_file())
        .filter(|p| !p.file_name().is_some_and(|n| n.to_string_lossy().starts_with('.')))
        .filter(|p| {
            p.extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| crate::probe::MEDIA_EXTENSIONS.contains(&e.to_ascii_lowercase().as_str()))
        })
        .collect();
    v.sort();
    Ok(v)
}

/// Pair every target with exactly one file per donor list by key.
pub fn pair(targets: &[PathBuf], donor_lists: &[Vec<PathBuf>]) -> (Vec<Pair>, Vec<Unpaired>) {
    let indexed: Vec<BTreeMap<String, Vec<&PathBuf>>> = donor_lists
        .iter()
        .map(|l| {
            let mut m: BTreeMap<String, Vec<&PathBuf>> = BTreeMap::new();
            for p in l {
                m.entry(key(p)).or_default().push(p);
            }
            m
        })
        .collect();
    let (mut pairs, mut unpaired) = (Vec::new(), Vec::new());
    for t in targets {
        let k = key(t);
        let mut donors = Vec::new();
        let mut why = None;
        for (i, m) in indexed.iter().enumerate() {
            match m.get(&k).map(|v| v.as_slice()) {
                Some([one]) => donors.push((*one).clone()),
                Some(many) => {
                    why = Some(format!("{} files match {k:?} in donor folder {}", many.len(), i + 1));
                    break;
                }
                None => {
                    why = Some(format!("no file matches {k:?} in donor folder {}", i + 1));
                    break;
                }
            }
        }
        match why {
            None => pairs.push(Pair { key: k, target: t.clone(), donors }),
            Some(reason) => unpaired.push(Unpaired { target: t.clone(), reason }),
        }
    }
    (pairs, unpaired)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_episode_keys() {
        assert_eq!(episode_key("Show.S01E02.1080p.mkv").as_deref(), Some("S01E02"));
        assert_eq!(episode_key("show s1e2 german.mp4").as_deref(), Some("S01E02"));
        assert_eq!(episode_key("Show - 1x02 - Title.mkv").as_deref(), Some("S01E02"));
        assert_eq!(episode_key("Film (2024) 2160p.mkv"), None);
        assert_eq!(episode_key("1920x1080.mkv"), None);
    }

    #[test]
    fn film_titles_ignore_release_tags() {
        let a = title_key(Path::new("The Wild Robot_(2024)_WEBDL-2160p.mkv"));
        let b = title_key(Path::new("The Wild Robot_DE.mp4"));
        assert_eq!(a, "the wild robot");
        assert_eq!(a, b);
    }

    #[test]
    fn pairs_by_key_and_reports_the_rest() {
        let t: Vec<PathBuf> =
            ["Show.S01E01.mkv", "Show.S01E02.mkv", "Show.S01E03.mkv"].iter().map(PathBuf::from).collect();
        let d: Vec<PathBuf> = ["show s01e02 GER.mp4", "show s01e01 GER.mp4"].iter().map(PathBuf::from).collect();
        let (p, u) = pair(&t, &[d]);
        assert_eq!(p.len(), 2);
        assert_eq!(p[0].donors[0], PathBuf::from("show s01e01 GER.mp4"));
        assert_eq!(u.len(), 1);
        assert!(u[0].reason.contains("S01E03"));
    }
}
