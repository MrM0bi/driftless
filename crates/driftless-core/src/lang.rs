//! Language codes. Containers disagree on ISO 639 flavours (mkvmerge writes `ger`, others `deu`
//! or `de`), so every comparison goes through [`normalize`].

use std::path::Path;

/// One language: ISO 639-2/B (what Matroska stores), 639-2/T, 639-1 and English name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Lang {
    pub bib: &'static str,
    pub term: &'static str,
    pub alpha2: &'static str,
    pub name: &'static str,
    /// Extra spellings seen in file names (native names).
    pub aliases: &'static [&'static str],
}

macro_rules! l {
    ($b:literal, $t:literal, $a:literal, $n:literal $(, $al:literal)*) => {
        Lang { bib: $b, term: $t, alpha2: $a, name: $n, aliases: &[$($al),*] }
    };
}

pub const LANGS: &[Lang] = &[
    l!("eng", "eng", "en", "English"),
    l!("ger", "deu", "de", "German", "deutsch"),
    l!("fre", "fra", "fr", "French", "francais", "vf", "vff"),
    l!("spa", "spa", "es", "Spanish", "espanol", "castellano"),
    l!("ita", "ita", "it", "Italian", "italiano"),
    l!("por", "por", "pt", "Portuguese", "portugues"),
    l!("dut", "nld", "nl", "Dutch", "nederlands"),
    l!("rus", "rus", "ru", "Russian"),
    l!("pol", "pol", "pl", "Polish", "polski"),
    l!("cze", "ces", "cs", "Czech"),
    l!("slo", "slk", "sk", "Slovak"),
    l!("hun", "hun", "hu", "Hungarian", "magyar"),
    l!("swe", "swe", "sv", "Swedish", "svenska"),
    l!("nor", "nor", "no", "Norwegian", "norsk"),
    l!("dan", "dan", "da", "Danish", "dansk"),
    l!("fin", "fin", "fi", "Finnish", "suomi"),
    l!("tur", "tur", "tr", "Turkish", "turkce"),
    l!("gre", "ell", "el", "Greek"),
    l!("jpn", "jpn", "ja", "Japanese"),
    l!("kor", "kor", "ko", "Korean"),
    l!("chi", "zho", "zh", "Chinese"),
    l!("ara", "ara", "ar", "Arabic"),
    l!("hin", "hin", "hi", "Hindi"),
    l!("ukr", "ukr", "uk", "Ukrainian"),
    l!("rum", "ron", "ro", "Romanian"),
    l!("bul", "bul", "bg", "Bulgarian"),
    l!("hrv", "hrv", "hr", "Croatian"),
    l!("srp", "srp", "sr", "Serbian"),
    l!("heb", "heb", "he", "Hebrew"),
    l!("tha", "tha", "th", "Thai"),
    l!("vie", "vie", "vi", "Vietnamese"),
    l!("ind", "ind", "id", "Indonesian"),
];

/// Resolve any common spelling (`ger`, `deu`, `de`, `de-DE`, `German`) to a [`Lang`].
/// `und`, `mul`, `zxx` and unknown codes give `None`.
pub fn normalize(code: &str) -> Option<&'static Lang> {
    let c = code.trim().to_ascii_lowercase();
    let c = c.split(['-', '_']).next().unwrap_or("");
    if c.is_empty() {
        return None;
    }
    LANGS.iter().find(|l| {
        l.bib == c || l.term == c || l.alpha2 == c || l.name.eq_ignore_ascii_case(c) || l.aliases.contains(&c)
    })
}

/// Guess a language from tokens in a file name, e.g. `Film_DE.mp4` or `Film.German.DL.mkv`.
/// Two- and three-letter codes count only when written in capitals (`IT` yes, `it` no) to avoid
/// matching ordinary words; full names count in any case. The last match wins (suffix convention).
pub fn guess_from_filename(path: &Path) -> Option<&'static Lang> {
    let stem = path.file_stem()?.to_string_lossy();
    let mut found = None;
    for tok in stem.split(|c: char| !c.is_alphanumeric()).filter(|t| !t.is_empty()) {
        let lower = tok.to_ascii_lowercase();
        let hit = if tok.len() <= 3 {
            if tok.chars().all(|c| c.is_ascii_uppercase()) {
                LANGS.iter().find(|l| l.alpha2 == lower || l.bib == lower || l.term == lower)
            } else {
                None
            }
        } else {
            LANGS.iter().find(|l| l.name.eq_ignore_ascii_case(&lower) || l.aliases.contains(&lower.as_str()))
        };
        if hit.is_some() {
            found = hit;
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_german_variants() {
        for c in ["ger", "deu", "de", "DE", "de-DE", "German"] {
            assert_eq!(normalize(c).map(|l| l.bib), Some("ger"), "{c}");
        }
        assert!(normalize("und").is_none());
    }

    #[test]
    fn guesses_from_filenames() {
        let g = |s: &str| guess_from_filename(Path::new(s)).map(|l| l.bib);
        assert_eq!(g("Southpaw_DE.mp4"), Some("ger"));
        assert_eq!(g("The Wild Robot_DE.mp4"), Some("ger"));
        assert_eq!(g("Film.2019.German.DL.1080p.mkv"), Some("ger"));
        assert_eq!(g("it follows.mkv"), None);
        assert_eq!(g("Movie_EN.mp4"), Some("eng"));
    }
}
