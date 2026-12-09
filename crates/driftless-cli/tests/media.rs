//! Regression tests against the real test sets (see docs/testing.md).
//!
//! Slow and dependent on local media, so `#[ignore]`d: run with
//! `cargo test -p driftless-cli --test media -- --ignored`. Each test skips (passes) when its
//! files are absent. `DRIFTLESS_MEDIA` overrides the media directory (default `/mnt/s/Temp`).

use serde_json::Value;
use std::path::PathBuf;
use std::process::Command;

fn media(name: &str) -> Option<PathBuf> {
    let dir = std::env::var_os("DRIFTLESS_MEDIA").map(PathBuf::from).unwrap_or_else(|| "/mnt/s/Temp".into());
    let p = dir.join(name);
    if p.is_file() {
        Some(p)
    } else {
        eprintln!("skipping: {} not found", p.display());
        None
    }
}

fn analyze(target: &PathBuf, donor: &PathBuf) -> Value {
    let out = Command::new(env!("CARGO_BIN_EXE_driftless"))
        .args(["analyze", "--json", "-q"])
        .arg(target)
        .arg(donor)
        .output()
        .expect("run driftless");
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    serde_json::from_slice(&out.stdout).expect("json")
}

#[test]
#[ignore]
fn southpaw_needs_1001_speedup_and_has_edit_steps() {
    let (Some(t), Some(d)) = (media("Southpaw_EN.mp4"), media("Southpaw_DE.mp4")) else { return };
    let v = analyze(&t, &d);
    let a = &v["analysis"];
    assert_eq!(a["speed"]["exact"]["num"], 1001);
    assert_eq!(a["speed"]["exact"]["den"], 1000);
    // Known ground truth: ~10.93-10.98 s at the start, steps of up to ~90 ms later on.
    let first = a["segments"][0]["offset"].as_f64().unwrap();
    assert!((10.93..=11.0).contains(&first), "first segment offset {first}");
    assert!(a["segments"].as_array().unwrap().len() >= 3, "edit steps not found");
    assert!(a["stats"]["within_tolerance"].as_f64().unwrap() >= 0.95);
    assert!(a["stats"]["p95_abs_ms"].as_f64().unwrap() <= 20.0);
    assert_eq!(v["plan"]["language"], "ger");
}

#[test]
#[ignore]
fn wild_robot_audio_is_same_speed_despite_fps_flag() {
    let (Some(t), Some(d)) = (media("The Wild Robot_(2024)_WEBDL-2160p.mkv"), media("The Wild Robot_DE.mp4")) else {
        return;
    };
    let v = analyze(&t, &d);
    let a = &v["analysis"];
    // The donor is flagged 24 fps but its audio runs at the target's speed.
    assert_eq!(a["speed"]["exact"]["num"], 1);
    let off = a["offset"].as_f64().unwrap();
    assert!((-0.05..=0.0).contains(&off), "offset {off}");
    assert!(a["stats"]["within_tolerance"].as_f64().unwrap() >= 0.95);
}
