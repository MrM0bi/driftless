//! Locating and running the external tools (ffmpeg, ffprobe).

use anyhow::{Context, Result, bail};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// Paths of the external binaries. `DRIFTLESS_FFMPEG` / `DRIFTLESS_FFPROBE` override the PATH lookup.
#[derive(Clone, Debug)]
pub struct Tools {
    pub ffmpeg: PathBuf,
    pub ffprobe: PathBuf,
}

impl Tools {
    pub fn locate() -> Result<Self> {
        Ok(Tools { ffmpeg: find("ffmpeg", "DRIFTLESS_FFMPEG")?, ffprobe: find("ffprobe", "DRIFTLESS_FFPROBE")? })
    }

    /// An ffmpeg command with the flags every invocation wants.
    pub fn ffmpeg(&self) -> Command {
        let mut c = Command::new(&self.ffmpeg);
        c.args(["-nostdin", "-hide_banner", "-loglevel", "error"]);
        c
    }
}

fn find(name: &str, env: &str) -> Result<PathBuf> {
    if let Some(p) = std::env::var_os(env) {
        return Ok(PathBuf::from(p));
    }
    let exe = if cfg!(windows) { format!("{name}.exe") } else { name.to_string() };
    let paths = std::env::var_os("PATH").unwrap_or_default();
    for dir in std::env::split_paths(&paths) {
        let p = dir.join(&exe);
        if p.is_file() {
            return Ok(p);
        }
    }
    // Next to our own executable (portable Windows bundle).
    if let Ok(me) = std::env::current_exe() {
        if let Some(p) = me.parent().map(|d| d.join(&exe)).filter(|p| p.is_file()) {
            return Ok(p);
        }
    }
    bail!("{name} not found on PATH (set {env} to its full path)")
}

/// Run a command to completion and return stdout; stderr goes into the error on failure.
pub fn run_capture(cmd: &mut Command) -> Result<Vec<u8>> {
    let out = cmd.stdin(Stdio::null()).output().with_context(|| format!("failed to start {:?}", cmd.get_program()))?;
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
