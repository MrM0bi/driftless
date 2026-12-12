//! Batch pairing: match target files with donor files from one or more folders, by episode
//! (`S01E02`, `1x02`, `E24`, `Episode 24`) or, for films, by title (exact after dropping release
//! tags, else clearly the most similar); then run each pair (skip, or analyze, mux and verify).

use crate::analyze::{self, Analysis, AnalyzeOptions};
use crate::pipeline::{self, MuxOptions};
use crate::plan::Kind;
use crate::verify::{Verdict, Verification};
use crate::{MediaInfo, Plan, PlanOptions, Progress, Tools, probe, report};
use anyhow::Result;
use serde::Serialize;
use std::path::{Path, PathBuf};

/// How a donor file was matched to its target, strongest first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Match {
    /// Chosen by hand.
    Manual,
    /// Same season and episode.
    Episode,
    /// Same episode number; one side names no season.
    EpisodeNumber,
    /// Same title once year, release and language tags are dropped.
    Title,
    /// The clearly most similar title: worth a look.
    Similar,
}

impl Match {
    pub fn word(self) -> &'static str {
        match self {
            Match::Manual => "chosen by hand",
            Match::Episode => "by episode",
            Match::EpisodeNumber => "by episode number",
            Match::Title => "by title",
            Match::Similar => "by similar title",
        }
    }
}

/// One target with its donors (one per donor folder, in folder order).
#[derive(Clone, Debug, PartialEq)]
pub struct Pair {
    pub key: String,
    pub target: PathBuf,
    pub donors: Vec<PathBuf>,
    /// How each donor was matched.
    pub how: Vec<Match>,
}

/// Why a target got no pair.
#[derive(Clone, Debug, PartialEq)]
pub struct Unpaired {
    pub target: PathBuf,
    pub reason: String,
}

/// A donor folder's answer for one target: the file and how, or why none.
pub type Slot = Result<(PathBuf, Match), String>;

/// Season (when named) and episode: `S01E02`, `s1e2`, `S01.E02`, `1x02`, `E24`, `EP24`, `Ep. 24`,
/// `Episode 24`, `Folge 24`.
pub fn episode(name: &str) -> Option<(Option<u32>, u32)> {
    let b = name.as_bytes();
    let lower = name.to_ascii_lowercase();
    let l = lower.as_bytes();
    let digits = |mut i: usize, max: usize| -> (usize, usize) {
        let start = i;
        while i < b.len() && b[i].is_ascii_digit() && i - start < max {
            i += 1;
        }
        (start, i)
    };
    let num = |a: usize, z: usize| name[a..z].parse::<u32>().ok();
    let ends = |i: usize| i == b.len() || !b[i].is_ascii_alphanumeric();
    let sep = |i: usize| if i < b.len() && matches!(b[i], b' ' | b'.' | b'_' | b'-') { i + 1 } else { i };
    let mut loose = None;
    for i in 0..b.len() {
        if i > 0 && b[i - 1].is_ascii_alphanumeric() {
            continue;
        }
        // SxxEyy (an optional separator between).
        if l[i] == b's' {
            let (s0, s1) = digits(i + 1, 3);
            let e = sep(s1);
            if s1 > s0 && e < b.len() && l[e] == b'e' {
                let (e0, e1) = digits(e + 1, 4);
                if e1 > e0 && ends(e1) {
                    return Some((num(s0, s1), num(e0, e1)?));
                }
            }
        }
        // 1x02
        if b[i].is_ascii_digit() {
            let (s0, s1) = digits(i, 2);
            if s1 < b.len() && l[s1] == b'x' {
                let (e0, e1) = digits(s1 + 1, 3);
                if e1 > e0 + 1 && ends(e1) {
                    return Some((num(s0, s1), num(e0, e1)?));
                }
            }
        }
        // E24, EP24, Ep. 24, Episode 24, Folge 24 (no season).
        if loose.is_none() {
            for word in ["episode", "folge", "ep", "e"] {
                if l[i..].starts_with(word.as_bytes()) {
                    let mut k = i + word.len();
                    if k < b.len() && b[k] == b'.' {
                        k += 1;
                    }
                    k = sep(k);
                    let (e0, e1) = digits(k, 4);
                    if e1 > e0 && ends(e1) {
                        loose = num(e0, e1).map(|e| (None, e));
                        break;
                    }
                }
            }
        }
    }
    loose
}

/// `S01E02` / `s1e2` / `1x02` → `S01E02`; `E24` when no season is named.
pub fn episode_key(name: &str) -> Option<String> {
    episode(name).map(|(s, e)| match s {
        Some(s) => format!("S{s:02}E{e:02}"),
        None => format!("E{e:02}"),
    })
}

/// Release tags that differ between releases of the same film and say nothing about the title.
const NOISE: &[&str] = &[
    "2160p", "1080p", "720p", "576p", "480p", "4k", "uhd", "hdr", "hdr10", "dv", "sdr", "webdl", "web", "webrip",
    "bluray", "bdrip", "brrip", "remux", "dvdrip", "hdtv", "x264", "x265", "h264", "h265", "hevc", "avc", "aac", "ac3",
    "eac3", "dts", "truehd", "atmos", "ddp", "dd", "multi", "dl", "dual", "german", "english", "french", "spanish",
    "italian", "en", "de", "fr", "es", "it", "eng", "ger", "deu", "fre", "fra", "spa", "ita", "proper", "repack",
    "extended", "internal",
];

fn title_words(path: &Path) -> Vec<String> {
    let stem = path.file_stem().map(|s| s.to_string_lossy().to_lowercase()).unwrap_or_default();
    stem.split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .filter(|w| !NOISE.contains(w))
        .filter(|w| !(w.len() == 4 && w.starts_with(['1', '2']) && w.chars().all(|c| c.is_ascii_digit())))
        .map(String::from)
        .collect()
}

/// Film key: lowercase words of the file stem without year, release tags and language codes.
pub fn title_key(path: &Path) -> String {
    title_words(path).join(" ")
}

/// Share of title words two files have in common (Dice coefficient, 0..1).
pub fn similarity(a: &Path, b: &Path) -> f64 {
    let (a, b) = (title_words(a), title_words(b));
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    let common = a.iter().filter(|w| b.contains(w)).count().min(b.iter().filter(|w| a.contains(w)).count());
    2.0 * common as f64 / (a.len() + b.len()) as f64
}

/// A similar title counts when it shares at least this much and leads the next one clearly.
const MIN_SIMILAR: f64 = 0.5;
const SIMILAR_LEAD: f64 = 0.15;

fn name(p: &Path) -> String {
    p.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
}

/// The target's key as shown in reasons: `S01E02`, `E24`, or the title.
pub fn key(path: &Path) -> String {
    episode_key(&name(path)).unwrap_or_else(|| title_key(path))
}

/// The donor file in `list` for `target`: by episode when the target names one, else by title.
pub fn match_one(target: &Path, list: &[PathBuf]) -> Slot {
    if let Some((ts, te)) = episode(&name(target)) {
        let k = episode_key(&name(target)).unwrap_or_default();
        let eps: Vec<(&PathBuf, (Option<u32>, u32))> =
            list.iter().filter_map(|p| episode(&name(p)).map(|e| (p, e))).collect();
        let exact: Vec<&PathBuf> = eps.iter().filter(|(_, e)| ts.is_some() && *e == (ts, te)).map(|x| x.0).collect();
        match exact.as_slice() {
            [one] => return Ok(((*one).clone(), Match::Episode)),
            [_, _, ..] => return Err(format!("{} files match {k}", exact.len())),
            [] => {}
        }
        let loose: Vec<&PathBuf> = eps
            .iter()
            .filter(|(_, (s, e))| *e == te && (s.is_none() || ts.is_none() || *s == ts))
            .map(|x| x.0)
            .collect();
        return match loose.as_slice() {
            [one] => Ok(((*one).clone(), Match::EpisodeNumber)),
            [] => Err(format!("no file matches {k:?}")),
            many => Err(format!("{} files match episode {te}", many.len())),
        };
    }
    let k = title_key(target);
    let same: Vec<&PathBuf> = list.iter().filter(|p| title_key(p) == k).collect();
    match same.as_slice() {
        [one] => return Ok(((*one).clone(), Match::Title)),
        [_, _, ..] => return Err(format!("{} files match {k:?}", same.len())),
        [] => {}
    }
    let mut scored: Vec<(f64, &PathBuf)> = list.iter().map(|p| (similarity(target, p), p)).collect();
    scored.sort_by(|a, b| b.0.total_cmp(&a.0));
    match scored.as_slice() {
        [(best, p), rest @ ..] if *best >= MIN_SIMILAR && rest.first().is_none_or(|n| best - n.0 >= SIMILAR_LEAD) => {
            Ok(((*p).clone(), Match::Similar))
        }
        [(best, p), (next, q), ..] if *best >= MIN_SIMILAR && best - next < SIMILAR_LEAD => {
            Err(format!("{} and {} match {k:?} about equally", name(p), name(q)))
        }
        _ => Err(format!("no file matches {k:?}")),
    }
}

/// Every target's slot per donor list. A donor file matched to several targets stays with the
/// strongest match; the others lose it (a tie loses it everywhere).
pub fn pair_slots(targets: &[PathBuf], donor_lists: &[Vec<PathBuf>]) -> Vec<(PathBuf, Vec<Slot>)> {
    let mut rows: Vec<(PathBuf, Vec<Slot>)> =
        targets.iter().map(|t| (t.clone(), donor_lists.iter().map(|l| match_one(t, l)).collect())).collect();
    for i in 0..donor_lists.len() {
        let claims: Vec<(usize, PathBuf, Match)> = rows
            .iter()
            .enumerate()
            .filter_map(|(r, (_, s))| s[i].as_ref().ok().map(|(p, m)| (r, p.clone(), *m)))
            .collect();
        for (r, p, m) in &claims {
            let rivals: Vec<&(usize, PathBuf, Match)> = claims.iter().filter(|c| c.1 == *p && c.0 != *r).collect();
            if rivals.is_empty() {
                continue;
            }
            let best = rivals.iter().map(|c| c.2).min().unwrap();
            if best <= *m {
                let other = name(&rows[rivals.iter().find(|c| c.2 == best).unwrap().0].0);
                rows[*r].1[i] = Err(format!("{} fits {other} as well", name(p)));
            }
        }
    }
    rows
}

/// Pair every target with exactly one file per donor list.
pub fn pair(targets: &[PathBuf], donor_lists: &[Vec<PathBuf>]) -> (Vec<Pair>, Vec<Unpaired>) {
    let (mut pairs, mut unpaired) = (Vec::new(), Vec::new());
    for (t, slots) in pair_slots(targets, donor_lists) {
        let missing = slots.iter().enumerate().find_map(|(i, s)| s.as_ref().err().map(|e| (i, e.clone())));
        match missing {
            Some((i, e)) => unpaired.push(Unpaired { target: t, reason: format!("{e} in donor folder {}", i + 1) }),
            None => {
                let (donors, how) = slots.into_iter().map(|s| s.unwrap()).unzip();
                pairs.push(Pair { key: key(&t), target: t, donors, how });
            }
        }
    }
    (pairs, unpaired)
}

/// Targets without earlier outputs: `Film.ger.mkv` next to `Film.mkv` is driftless' own output
/// (`<stem>.<languages>.mkv`), not a target of its own. Returns the targets and how many were left out.
pub fn without_outputs(targets: &[PathBuf]) -> (Vec<PathBuf>, usize) {
    let stem = |p: &Path| p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let is_output = |p: &PathBuf| {
        p.extension().is_some_and(|e| e.eq_ignore_ascii_case("mkv"))
            && targets.iter().any(|q| {
                q != p
                    && stem(p).strip_prefix(&format!("{}.", stem(q))).is_some_and(|tag| {
                        !tag.is_empty() && tag.split('.').all(|t| t == "dub" || crate::lang::normalize(t).is_some())
                    })
            })
    };
    let kept: Vec<PathBuf> = targets.iter().filter(|p| !is_output(p)).cloned().collect();
    let n = targets.len() - kept.len();
    (kept, n)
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

// ---- running a pair (shared by the CLI's `batch`, the GUI and the TUI) -----------------------

/// What became of one target.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Unpaired,
    Skip,
    WouldMux,
    Pass,
    /// Written, but the sync of a track could not be measured.
    Unverified,
    Fail,
    Error,
}

impl Status {
    /// `PASS`, `skip`, `would mux` (the CLI's summary words).
    pub fn word(self) -> &'static str {
        match self {
            Status::Unpaired => "unpaired",
            Status::Skip => "skip",
            Status::WouldMux => "would mux",
            Status::Pass => "PASS",
            Status::Unverified => "UNVERIFIED",
            Status::Fail => "FAIL",
            Status::Error => "error",
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct Outcome {
    pub status: Status,
    /// Why skipped, what would be written, the verification medians, the error.
    pub detail: String,
    /// The written (or, for a dry run, planned) file.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output: Option<PathBuf>,
    /// What the analysis and the verification measured (after a mux), for the drift graph.
    #[serde(skip)]
    pub measured: Option<std::sync::Arc<Measured>>,
}

/// A muxed pair's measurements: per donor the analysis, and the verification of the output.
#[derive(Debug)]
pub struct Measured {
    pub duration: f64,
    pub analyses: Vec<Analysis>,
    pub verification: Verification,
}

impl Outcome {
    pub fn new(status: Status, detail: impl Into<String>) -> Self {
        Outcome { status, detail: detail.into(), output: None, measured: None }
    }

    pub fn unpaired(u: &Unpaired) -> Self {
        Outcome::new(Status::Unpaired, u.reason.clone())
    }
}

/// Choices applied to every pair.
#[derive(Clone, Debug, Default)]
pub struct RunOptions {
    /// Per-donor dub tracks are taken from `plan.donors[i].audio`.
    pub analyze: AnalyzeOptions,
    /// `plan.output` is replaced per pair.
    pub plan: PlanOptions,
    pub mux: MuxOptions,
    /// Default: next to each target.
    pub out_dir: Option<PathBuf>,
    pub dry_run: bool,
}

/// Languages the chosen (or automatic) audio picks would add, per added track: the language given
/// for the track, else its tag, else guessed from the file name.
pub fn added_languages(t: &MediaInfo, donors: &[MediaInfo], plan: &PlanOptions) -> Vec<Option<String>> {
    let mut v = Vec::new();
    for (i, d) in donors.iter().enumerate() {
        let picks = match plan.donors.get(i).and_then(|o| o.audio.clone()) {
            Some(chosen) => chosen,
            None => analyze::pick_dub_track(t, d, None).map(|x| vec![x]).unwrap_or_default(),
        };
        v.extend(picks.iter().map(|&k| {
            let chosen = plan.donors.get(i).and_then(|o| crate::plan::names_for(o, Kind::Audio, k).language);
            chosen
                .as_deref()
                .and_then(crate::lang::normalize)
                .map(|l| l.bib.to_string())
                .or_else(|| d.audio.get(k).and_then(|a| a.language.clone()))
                .or_else(|| crate::lang::guess_from_filename(&d.path).map(|l| l.bib.to_string()))
        }));
    }
    v
}

/// Probe, skip (target has every added language, or the output exists without `force`), else
/// analyze, mux and verify like a single mux. `Err` for errors (and cancellation).
pub fn run_pair(tools: &Tools, pair: &Pair, o: &RunOptions, p: &dyn Progress) -> Result<Outcome> {
    let t = probe(tools, &pair.target)?;
    let ds: Vec<MediaInfo> = pair.donors.iter().map(|d| probe(tools, d)).collect::<Result<_>>()?;
    let langs = added_languages(&t, &ds, &o.plan);
    let have: Vec<&str> = t.audio.iter().filter_map(|a| a.language.as_deref()).collect();
    let tags: Vec<&str> = langs.iter().flatten().map(|s| s.as_str()).collect();
    if !langs.is_empty() && langs.iter().all(|l| l.as_deref().is_some_and(|l| have.contains(&l))) {
        return Ok(Outcome::new(Status::Skip, format!("target already has {}", tags.join(", "))));
    }
    let default_out = crate::mux::default_output(&pair.target, &tags);
    let output = match &o.out_dir {
        Some(d) => d.join(default_out.file_name().unwrap_or_default()),
        None => default_out,
    };
    if output.exists() && !o.mux.force {
        return Ok(Outcome::new(Status::Skip, format!("{} exists", report::name(&output))));
    }
    if o.dry_run {
        let names: Vec<String> = pair.donors.iter().map(|d| report::name(d)).collect();
        let detail = format!("+ {} -> {}", names.join(" + "), output.display());
        return Ok(Outcome { output: Some(output), ..Outcome::new(Status::WouldMux, detail) });
    }
    let mut analyses = Vec::new();
    for (i, d) in ds.iter().enumerate() {
        if ds.len() > 1 {
            p.stage(&format!("donor {} of {}: {}", i + 1, ds.len(), d.name()));
        }
        let dub = o.plan.donors.get(i).and_then(|x| x.audio.as_ref()).and_then(|a| a.first().copied());
        let opts = AnalyzeOptions { dub_track: dub, ..o.analyze.clone() };
        analyses.push(analyze::analyze(tools, &t, d, &opts, p)?);
    }
    let pairs: Vec<(&Analysis, &MediaInfo)> = analyses.iter().zip(&ds).collect();
    let plan = Plan::build(&t, &pairs, &PlanOptions { output: Some(output), ..o.plan.clone() })?;
    let r = pipeline::mux_and_verify(tools, &plan, &t, &ds, &o.mux, p)?;
    let detail = r
        .verification
        .tracks
        .iter()
        .map(|x| {
            if x.measured {
                format!("{} median {:.1} ms", x.label, x.stats.median_abs_ms)
            } else {
                format!("{} not measurable", x.label)
            }
        })
        .collect::<Vec<_>>()
        .join(", ");
    let status = match r.verdict {
        Verdict::Pass => Status::Pass,
        Verdict::Unverified => Status::Unverified,
        Verdict::Fail => Status::Fail,
    };
    let measured = Measured { duration: t.duration, analyses, verification: r.verification };
    Ok(Outcome { output: r.file, measured: Some(std::sync::Arc::new(measured)), ..Outcome::new(status, detail) })
}

/// 2 if any pair failed verification, else 1 if any errored, else 3 if any is unverified, else 0.
pub fn exit_code(statuses: impl IntoIterator<Item = Status>) -> i32 {
    let rank = |s: Status| match s {
        Status::Fail => 3,
        Status::Error => 2,
        Status::Unverified => 1,
        _ => 0,
    };
    match statuses.into_iter().map(rank).max().unwrap_or(0) {
        3 => 2,
        2 => 1,
        1 => 3,
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failures_outrank_errors_in_the_exit_code() {
        assert_eq!(exit_code([Status::Pass, Status::Skip, Status::Unpaired]), 0);
        assert_eq!(exit_code([Status::Error, Status::Pass]), 1);
        assert_eq!(exit_code([Status::Error, Status::Fail]), 2);
        assert_eq!(exit_code([Status::Unverified, Status::Pass]), 3);
        assert_eq!(exit_code([Status::Unverified, Status::Error]), 1);
        assert_eq!(exit_code([Status::Unverified, Status::Fail]), 2);
    }

    fn paths(v: &[&str]) -> Vec<PathBuf> {
        v.iter().map(PathBuf::from).collect()
    }

    fn info(path: &str, langs: &[Option<&str>]) -> MediaInfo {
        let audio = langs
            .iter()
            .enumerate()
            .map(|(k, l)| crate::probe::AudioStream {
                index: k + 1,
                order: k,
                codec: "aac".into(),
                channels: 2,
                channel_layout: None,
                sample_rate: 48_000,
                language: l.map(String::from),
                title: None,
                default: k == 0,
                bit_rate: None,
                initial_padding: 0,
                priming: 0,
            })
            .collect();
        MediaInfo {
            path: path.into(),
            format: "matroska".into(),
            duration: 0.0,
            video: None,
            audio,
            subtitles: vec![],
            attached_pics: vec![],
        }
    }

    #[test]
    fn a_given_language_names_the_added_track() {
        use crate::plan::{ALL_TRACKS, DonorOptions, TrackNames};
        let t = info("/t/Film.mkv", &[Some("eng")]);
        let d = info("/d/Film.mp4", &[None]);
        let mut plan = PlanOptions { donors: vec![DonorOptions::default()], ..PlanOptions::default() };
        assert_eq!(added_languages(&t, std::slice::from_ref(&d), &plan), vec![None]);
        let names = TrackNames { language: Some("deu".into()), title: None };
        plan.donors[0].names = vec![(Kind::Audio, ALL_TRACKS, names)];
        assert_eq!(added_languages(&t, &[d], &plan), vec![Some("ger".to_string())]);
    }

    #[test]
    fn earlier_outputs_are_not_targets() {
        let t = paths(&["/m/Film.mkv", "/m/Film.ger.mkv", "/m/Film.ger.fre.mkv", "/m/Film.Extended.mkv"]);
        let (kept, n) = without_outputs(&t);
        assert_eq!(kept, paths(&["/m/Film.mkv", "/m/Film.Extended.mkv"]));
        assert_eq!(n, 2);
    }

    #[test]
    fn finds_loose_episode_numbers() {
        assert_eq!(episode("Show - E24 - The End.mkv"), Some((None, 24)));
        assert_eq!(episode("show.ep.07.ger.mp4"), Some((None, 7)));
        assert_eq!(episode("Serie Folge 12.mp4"), Some((None, 12)));
        assert_eq!(episode("Show S01.E14.mkv"), Some((Some(1), 14)));
        assert_eq!(episode("Film.2024.EAC3.mkv"), None);
        assert_eq!(episode("Film.E-AC3.mkv"), None);
    }

    #[test]
    fn episodes_match_across_naming_schemes() {
        let t = paths(&["Show.S01E14.2160p.mkv", "Show.S01E15.2160p.mkv"]);
        let d = paths(&["Die Serie - Folge 14.mp4", "die.serie.e15.ger.mp4"]);
        let (p, u) = pair(&t, &[d]);
        assert!(u.is_empty(), "{u:?}");
        assert_eq!(p[0].donors[0], PathBuf::from("Die Serie - Folge 14.mp4"));
        assert_eq!(p[0].how, vec![Match::EpisodeNumber]);
    }

    #[test]
    fn films_match_by_the_clearly_most_similar_title() {
        let t = paths(&["The.Wild.Robot.2024.2160p.mkv", "Southpaw.2015.1080p.mkv"]);
        let d = paths(&["Wild Robot German.mp4", "Southpaw DE.mp4", "Something Else.mp4"]);
        let (p, u) = pair(&t, &[d]);
        assert!(u.is_empty(), "{u:?}");
        assert_eq!(p[0].how, vec![Match::Similar]);
        assert_eq!(p[1].how, vec![Match::Title]);
    }

    #[test]
    fn a_donor_claimed_twice_stays_with_the_stronger_match() {
        let t = paths(&["Show.S01E02.mkv", "Show E02 special.mkv"]);
        let d = paths(&["show s01e02 GER.mp4"]);
        let rows = pair_slots(&t, &[d]);
        assert!(rows[0].1[0].is_ok());
        assert!(rows[1].1[0].as_ref().unwrap_err().contains("as well"));
    }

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
