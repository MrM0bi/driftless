//! Locating and running the external tools (ffmpeg, ffprobe; mkvmerge when installed).

use anyhow::{Context, Result, bail};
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

fn find(name: &str, env: &str) -> Result<PathBuf> {
    if let Some(p) = std::env::var_os(env) {
        return Ok(PathBuf::from(p));
    }
    let exe = if cfg!(windows) { format!("{name}.exe") } else { name.to_string() };
    // Next to our own executable first: a portable bundle should use its own copy.
    if let Ok(me) = std::env::current_exe() {
        if let Some(p) = me.parent().map(|d| d.join(&exe)).filter(|p| p.is_file()) {
            return Ok(p);
        }
    }
    let paths = std::env::var_os("PATH").unwrap_or_default();
    for dir in std::env::split_paths(&paths) {
        let p = dir.join(&exe);
        if p.is_file() {
            return Ok(p);
        }
    }
    bail!("{name} not found on PATH (set {env} to its full path)")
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
