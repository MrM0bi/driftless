//! The full mux: render to a hidden partial file, verify, then publish or discard.
//! Shared by every front end so cleanup rules live in one place.

use crate::plan::Plan;
use crate::probe::MediaInfo;
use crate::verify::{self, Verification};
use crate::{Progress, Tools, mux};
use anyhow::{Result, bail};
use serde::Serialize;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug)]
pub struct MuxOptions {
    pub threshold_ms: f64,
    /// Keep a failed output as `*.FAILED.mkv` instead of deleting it.
    pub keep_failed: bool,
    /// Overwrite an existing output.
    pub force: bool,
    /// Also hash every copied stream (reads target and output completely).
    pub integrity: bool,
    pub cache_dir: Option<PathBuf>,
}

impl Default for MuxOptions {
    fn default() -> Self {
        MuxOptions {
            threshold_ms: 40.0,
            keep_failed: false,
            force: false,
            integrity: false,
            cache_dir: crate::decode::default_cache_dir(),
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct MuxResult {
    pub pass: bool,
    pub verification: Verification,
    /// Where the file ended up: the output on pass, `*.FAILED.mkv` with `keep_failed`, else none.
    pub file: Option<PathBuf>,
}

/// Fail early when the output exists (unless forced) or would overwrite an input.
pub fn check_output(plan: &Plan, force: bool) -> Result<()> {
    if plan.output == plan.target || plan.output == plan.donor {
        bail!("output must not be one of the input files");
    }
    if plan.output.exists() && !force {
        bail!("{} exists (use --force to overwrite)", plan.output.display());
    }
    Ok(())
}

/// Render, verify, and publish or discard. The partial file never survives an error.
pub fn mux_and_verify(
    tools: &Tools,
    plan: &Plan,
    target: &MediaInfo,
    donor: &MediaInfo,
    o: &MuxOptions,
    progress: &dyn Progress,
) -> Result<MuxResult> {
    check_output(plan, o.force)?;
    let partial = mux::partial_path(&plan.output);
    let result = (|| -> Result<Verification> {
        progress.stage("muxing");
        mux::render(tools, plan, target, donor, &partial, progress)?;
        let mut v = verify::verify(
            tools,
            &partial,
            target,
            plan.target_ref_track,
            target.audio.len(),
            plan.language.as_deref(),
            plan.nudge,
            o.threshold_ms,
            o.cache_dir.as_deref(),
            progress,
        )?;
        if o.integrity {
            let c = verify::integrity(tools, target, &partial, progress)?;
            v.pass &= c.pass;
            v.checks.push(c);
        }
        Ok(v)
    })();
    let v = match result {
        Ok(v) => v,
        Err(e) => {
            remove(&partial);
            return Err(e);
        }
    };
    let file = if v.pass {
        std::fs::rename(&partial, &plan.output)?;
        Some(plan.output.clone())
    } else if o.keep_failed {
        let failed = plan.output.with_extension("FAILED.mkv");
        std::fs::rename(&partial, &failed)?;
        Some(failed)
    } else {
        remove(&partial);
        None
    };
    Ok(MuxResult { pass: v.pass, verification: v, file })
}

fn remove(p: &Path) {
    let _ = std::fs::remove_file(p);
}
