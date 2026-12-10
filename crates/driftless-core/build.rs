//! The version, `YYYY-MM.N`: the month of the checked-out commit (UTC) and how many commits on its
//! first-parent line fall into that month (main is squash-merged: each merge counts one). Nothing is
//! committed for it; CI and local builds of the same commit agree. `DRIFTLESS_VERSION` overrides it;
//! without git (a source archive) it falls back to the Cargo version.
use std::process::Command;

fn git(args: &[&str]) -> Option<String> {
    let o = Command::new("git").args(args).env("TZ", "UTC").output().ok()?;
    o.status.success().then(|| String::from_utf8_lossy(&o.stdout).trim().to_string()).filter(|s| !s.is_empty())
}

fn from_git() -> Option<String> {
    let month = git(&["log", "-1", "--format=%cd", "--date=format-local:%Y-%m"])?;
    let since = format!("--since={month}-01T00:00:00Z");
    let n = git(&["rev-list", "--count", "--first-parent", &since, "HEAD"])?;
    Some(format!("{month}.{n}"))
}

fn main() {
    println!("cargo:rerun-if-env-changed=DRIFTLESS_VERSION");
    if let Some(dir) = git(&["rev-parse", "--absolute-git-dir"]) {
        // HEAD moves on checkout; logs/HEAD on every commit, pull and checkout.
        println!("cargo:rerun-if-changed={dir}/HEAD");
        println!("cargo:rerun-if-changed={dir}/logs/HEAD");
    }
    let v = std::env::var("DRIFTLESS_VERSION")
        .ok()
        .filter(|v| !v.is_empty())
        .or_else(from_git)
        .unwrap_or_else(|| std::env::var("CARGO_PKG_VERSION").unwrap());
    println!("cargo:rustc-env=DRIFTLESS_VERSION={v}");
}
