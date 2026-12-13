//! Locating and running the external tools (ffmpeg, ffprobe; mkvmerge when installed), and
//! checking that everything driftless needs is there (`check`).

use anyhow::{Context, Result, bail};
use serde::Serialize;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// Paths of the external binaries. `DRIFTLESS_FFMPEG` / `DRIFTLESS_FFPROBE` / `DRIFTLESS_MKVMERGE`
/// override the lookup.
#[derive(Clone, Debug)]
pub struct Tools {
    pub ffmpeg: PathBuf,
    pub ffprobe: PathBuf,
    /// Optional; used as the muxer for Matroska targets when present.
    pub mkvmerge: Option<PathBuf>,
}

impl Tools {
    pub fn locate() -> Result<Self> {
        Ok(Tools {
            ffmpeg: find("ffmpeg", "DRIFTLESS_FFMPEG")?,
            ffprobe: find("ffprobe", "DRIFTLESS_FFPROBE")?,
            mkvmerge: find("mkvmerge", "DRIFTLESS_MKVMERGE").ok().or_else(mkvtoolnix_default),
        })
    }

    /// An ffmpeg command with the flags every invocation wants.
    pub fn ffmpeg(&self) -> Command {
        let mut c = command(&self.ffmpeg);
        c.args(["-nostdin", "-hide_banner", "-loglevel", "error"]);
        c
    }

    pub fn ffprobe(&self) -> Command {
        command(&self.ffprobe)
    }

    /// Whether this ffmpeg leaves the encoder priming in when decoding lossy audio from Matroska,
    /// although the file signals it (first block before 0, `initial_padding`). ffmpeg 8 does
    /// (AAC: the sound comes 1024 samples late), ffmpeg 9 drops it as players should. Measured once
    /// per process: a click at sample 4800, encoded to AAC in Matroska and decoded again.
    pub fn keeps_matroska_priming(&self) -> bool {
        static KEEPS: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        *KEEPS.get_or_init(|| self.measure_priming().unwrap_or(false))
    }

    fn measure_priming(&self) -> Option<bool> {
        let mut enc = self
            .ffmpeg()
            .args(["-f", "lavfi", "-i", "aevalsrc=if(eq(n\\,4800)\\,0.9\\,0):s=48000:d=0.5"])
            .args(["-c:a", "aac", "-f", "matroska", "pipe:1"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        let mut dec = self
            .ffmpeg()
            .args(["-i", "pipe:0", "-af", "aresample=async=1:first_pts=0", "-ac", "1", "-f", "f32le", "pipe:1"])
            .stdin(Stdio::from(enc.stdout.take()?))
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        let mut out = Vec::new();
        std::io::Read::read_to_end(&mut dec.stdout.take()?, &mut out).ok()?;
        let _ = (enc.wait(), dec.wait());
        let peak = out
            .chunks_exact(4)
            .map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]).abs())
            .enumerate()
            .max_by(|a, b| a.1.total_cmp(&b.1))?;
        (peak.1 > 0.1).then_some(peak.0 > 4800 + 512)
    }
}

/// A command that opens no console window on Windows (the GUI has none, and each ffmpeg run would
/// flash one).
pub fn command(program: &Path) -> Command {
    #[allow(unused_mut)]
    let mut c = Command::new(program);
    // Never inherit stdout: `driftless mcp` speaks its protocol there. Callers that read it pipe it.
    c.stdout(std::process::Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        c.creation_flags(CREATE_NO_WINDOW);
    }
    c
}

/// Show `file` in the system's file manager: selected in Explorer (Windows) or Finder (macOS), its
/// folder opened elsewhere (`xdg-open`). Fire and forget.
pub fn reveal(file: &Path) {
    let dir = file.parent().unwrap_or(file);
    let mut c = if cfg!(windows) {
        let mut c = command(Path::new("explorer"));
        c.arg(format!("/select,{}", file.display()));
        c
    } else if cfg!(target_os = "macos") {
        let mut c = command(Path::new("open"));
        c.arg("-R").arg(file);
        c
    } else {
        let mut c = command(Path::new("xdg-open"));
        c.arg(dir);
        c
    };
    let _ = c.stdin(Stdio::null()).stderr(Stdio::null()).spawn();
}

/// MKVToolNix's default install folder on Windows (it does not add itself to PATH).
fn mkvtoolnix_default() -> Option<PathBuf> {
    if !cfg!(windows) {
        return None;
    }
    ["ProgramFiles", "ProgramFiles(x86)"]
        .iter()
        .filter_map(std::env::var_os)
        .map(|d| PathBuf::from(d).join("MKVToolNix").join("mkvmerge.exe"))
        .find(|p| p.is_file())
}

/// Where to get ffmpeg and ffprobe.
pub const FFMPEG_URL: &str = "https://ffmpeg.org/download.html";
/// Where to get mkvmerge.
pub const MKVTOOLNIX_URL: &str = "https://mkvtoolnix.download/downloads.html";
/// Where to get `xdg-open` (Linux "show in folder").
pub const XDG_UTILS_URL: &str = "https://www.freedesktop.org/wiki/Software/xdg-utils/";
/// The XDG desktop portal (Linux file dialogs).
pub const PORTAL_URL: &str = "https://flatpak.github.io/xdg-desktop-portal/";

fn find(name: &str, env: &str) -> Result<PathBuf> {
    if let Some(p) = std::env::var_os(env) {
        return Ok(PathBuf::from(p));
    }
    let exe = if cfg!(windows) { format!("{name}.exe") } else { name.to_string() };
    // Next to our own executable first (or in its `ffmpeg` folder, as the Windows release ships
    // it): a portable bundle should use its own copy.
    if let Some(dir) = std::env::current_exe().ok().and_then(|me| me.parent().map(Path::to_path_buf)) {
        if let Some(p) = [dir.join(&exe), dir.join("ffmpeg").join(&exe)].into_iter().find(|p| p.is_file()) {
            return Ok(p);
        }
    }
    if let Some(p) = on_path(&exe) {
        return Ok(p);
    }
    let url = if name == "mkvmerge" { MKVTOOLNIX_URL } else { FFMPEG_URL };
    bail!("{name} not found next to driftless or on PATH (get it from {url}, or set {env} to its full path)")
}

fn on_path(exe: &str) -> Option<PathBuf> {
    let paths = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&paths).map(|d| d.join(exe)).find(|p| p.is_file())
}

/// One line of the installation check: a tool or system piece, found or not.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Check {
    /// What was checked ("ffmpeg", "mkvmerge", "file dialogs", ...).
    pub name: String,
    pub ok: bool,
    /// Without it driftless cannot analyze or mux at all; otherwise only a feature is missing.
    pub required: bool,
    /// Found: where (and which version). Missing: what does not work without it.
    pub detail: String,
    /// Where to get it; set for missing pieces.
    pub url: Option<String>,
}

impl Check {
    pub fn found(name: &str, required: bool, detail: impl Into<String>) -> Self {
        Check { name: name.into(), ok: true, required, detail: detail.into(), url: None }
    }

    pub fn missing(name: &str, required: bool, detail: impl Into<String>, url: Option<&str>) -> Self {
        Check { name: name.into(), ok: false, required, detail: detail.into(), url: url.map(Into::into) }
    }

    /// One line for logs and terminals: `ffmpeg: not found ... (get it: URL)`.
    pub fn line(&self) -> String {
        match &self.url {
            Some(u) if !self.ok => format!("{}: {} (get it: {u})", self.name, self.detail),
            _ => format!("{}: {}", self.name, self.detail),
        }
    }
}

/// Encoders driftless can render with: FLAC (the default) is required, the rest only for `--codec`.
const ENCODERS: &[&str] = &["flac", "aac", "ac3", "eac3", "libopus"];

/// Check the external tools: ffmpeg and ffprobe (with the encoders and the `setts` bitstream
/// filter driftless uses), mkvmerge, on Linux `xdg-open`, and the envelope cache's size. Runs
/// ffmpeg twice (fast). Front ends add their own system checks (the GUI: file dialogs, audio
/// output).
pub fn check() -> Vec<Check> {
    let mut v = Vec::new();
    match find("ffmpeg", "DRIFTLESS_FFMPEG") {
        Ok(p) => {
            let t = Tools { ffmpeg: p.clone(), ffprobe: PathBuf::new(), mkvmerge: None };
            let version = run_capture(t.ffmpeg().arg("-version"))
                .map(|o| String::from_utf8_lossy(&o).lines().next().unwrap_or_default().to_string());
            match version {
                Ok(ver) => {
                    let ver = ver.split_whitespace().nth(2).map(|s| format!(" (version {s})")).unwrap_or_default();
                    v.push(Check::found("ffmpeg", true, format!("{}{ver}", p.display())));
                    v.extend(ffmpeg_features(&t));
                }
                Err(e) => v.push(Check::missing(
                    "ffmpeg",
                    true,
                    format!("{} does not run: {e:#}", p.display()),
                    Some(FFMPEG_URL),
                )),
            }
        }
        Err(_) => v.push(Check::missing(
            "ffmpeg",
            true,
            "not found next to driftless or on PATH; nothing works without it",
            Some(FFMPEG_URL),
        )),
    }
    v.push(match find("ffprobe", "DRIFTLESS_FFPROBE") {
        Ok(p) => Check::found("ffprobe", true, p.display().to_string()),
        Err(_) => Check::missing(
            "ffprobe",
            true,
            "not found next to driftless or on PATH; nothing works without it (it comes with ffmpeg)",
            Some(FFMPEG_URL),
        ),
    });
    v.push(match find("mkvmerge", "DRIFTLESS_MKVMERGE").ok().or_else(mkvtoolnix_default) {
        Some(p) => Check::found("mkvmerge", false, p.display().to_string()),
        None => Check::missing(
            "mkvmerge",
            false,
            "not found: Matroska outputs are muxed by ffmpeg instead",
            Some(MKVTOOLNIX_URL),
        ),
    });
    if cfg!(all(unix, not(target_os = "macos"))) {
        v.push(match on_path("xdg-open") {
            Some(p) => Check::found("xdg-open", false, p.display().to_string()),
            None => {
                Check::missing("xdg-open", false, "not found: \"show in folder\" does nothing", Some(XDG_UTILS_URL))
            }
        });
    }
    v.push(crate::cache::check());
    v
}

/// The encoders and the `setts` bitstream filter in this ffmpeg build.
fn ffmpeg_features(t: &Tools) -> Vec<Check> {
    let mut v = Vec::new();
    let encoders = run_capture(t.ffmpeg().arg("-encoders")).map(|o| parse_encoders(&String::from_utf8_lossy(&o)));
    let encoders = encoders.unwrap_or_default();
    let missing: Vec<&str> = ENCODERS.iter().copied().filter(|e| !encoders.iter().any(|x| x == e)).collect();
    if missing.contains(&"flac") {
        v.push(Check::missing(
            "ffmpeg encoders",
            true,
            "this ffmpeg has no FLAC encoder: retimed dubs cannot be rendered",
            Some(FFMPEG_URL),
        ));
    } else if !missing.is_empty() {
        let detail = format!("missing {}: only needed for `--codec` with them", missing.join(", "));
        v.push(Check::missing("ffmpeg encoders", false, detail, Some(FFMPEG_URL)));
    }
    let bsfs =
        run_capture(t.ffmpeg().arg("-bsfs")).map(|o| String::from_utf8_lossy(&o).lines().any(|l| l.trim() == "setts"));
    if !bsfs.unwrap_or(false) {
        let detail = "this ffmpeg has no `setts` filter (needs ffmpeg 4.4 or newer): donor subtitles cannot be retimed";
        v.push(Check::missing("ffmpeg setts", false, detail, Some(FFMPEG_URL)));
    }
    v
}

/// Encoder names from `ffmpeg -encoders` (` A....D flac   FLAC (Free Lossless Audio Codec)`).
fn parse_encoders(out: &str) -> Vec<String> {
    out.lines()
        .skip_while(|l| !l.trim_start().starts_with("------"))
        .skip(1)
        .filter_map(|l| {
            let mut w = l.split_whitespace();
            w.next().filter(|f| f.len() == 6)?;
            w.next().map(str::to_string)
        })
        .collect()
}

/// Run a command to completion and return stdout; stderr goes into the error on failure.
pub fn run_capture(cmd: &mut Command) -> Result<Vec<u8>> {
    let out = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .with_context(|| format!("failed to start {:?}", cmd.get_program()))?;
    if !out.status.success() {
        bail!(
            "{:?} failed ({}): {}",
            Path::new(cmd.get_program()).file_name().unwrap_or_default(),
            out.status,
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(out.stdout)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encoders_parsed_after_the_legend() {
        let out = "Encoders:\n V..... = Video\n A..... = Audio\n ------\n V....D a64multi   Multicolor charset\n A....D flac                 FLAC (Free Lossless Audio Codec)\n A....D libopus              libopus Opus (codec opus)\n";
        assert_eq!(parse_encoders(out), ["a64multi", "flac", "libopus"]);
    }

    #[test]
    fn missing_line_carries_the_link() {
        let c = Check::missing("mkvmerge", false, "not found", Some(MKVTOOLNIX_URL));
        assert_eq!(c.line(), format!("mkvmerge: not found (get it: {MKVTOOLNIX_URL})"));
        assert_eq!(Check::found("ffprobe", true, "/usr/bin/ffprobe").line(), "ffprobe: /usr/bin/ffprobe");
    }
}
