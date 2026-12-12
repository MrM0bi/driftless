//! The full mux: render to a hidden partial file, verify, then publish or discard.
//! Shared by every front end so cleanup rules live in one place.

use crate::plan::Plan;
use crate::probe::MediaInfo;
use crate::verify::{self, Verdict, Verification};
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
    pub verdict: Verdict,
    /// `verdict == Pass`.
    pub pass: bool,
    /// Muxer warnings and the fixes driftless applied.
    pub mux: mux::MuxReport,
    pub verification: Verification,
    /// Where the file ended up: the output on pass or unverified, `*.FAILED.mkv` with `keep_failed`,
    /// else none.
    pub file: Option<PathBuf>,
}

/// Fail early when the output exists (unless forced) or would overwrite an input.
pub fn check_output(plan: &Plan, force: bool) -> Result<()> {
    if plan.inputs().contains(&plan.output.as_path()) {
        bail!("output must not be one of the input files");
    }
    if plan.output.exists() && !force {
        bail!("{} exists (use --force to overwrite)", plan.output.display());
    }
    Ok(())
}

/// Render, verify, and publish or discard. The partial file never survives an error.
/// `donors[i]` is the probe of `plan.donors[i]`.
pub fn mux_and_verify(
    tools: &Tools,
    plan: &Plan,
    target: &MediaInfo,
    donors: &[MediaInfo],
    o: &MuxOptions,
    progress: &dyn Progress,
) -> Result<MuxResult> {
    check_output(plan, o.force)?;
    if donors.len() != plan.donors.len() {
        bail!("{} donor probes for {} donors", donors.len(), plan.donors.len());
    }
    let partial = mux::partial_path(&plan.output);
    let mut report = mux::MuxReport::default();
    let result = (|| -> Result<Verification> {
        report = mux::render(tools, plan, target, donors, &partial, progress)?;
        let exp = verify::Expected::from_plan(plan);
        let mut v = verify::verify(tools, &partial, target, &exp, o.threshold_ms, o.cache_dir.as_deref(), progress)?;
        if o.integrity {
            v.checks.push(verify::integrity(tools, plan, target, &partial, progress)?);
            v.verdict = Verdict::of(&v.checks, &v.tracks);
            v.pass = v.verdict == Verdict::Pass;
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
    let file = if v.verdict.keeps() {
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
    Ok(MuxResult { verdict: v.verdict, pass: v.pass, mux: report, verification: v, file })
}

fn remove(p: &Path) {
    let _ = std::fs::remove_file(p);
}
