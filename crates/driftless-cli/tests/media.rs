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
    // The German release starts 11 s later (logos) and runs its end credits 6.8 s later.
    assert_eq!(a["gaps"][0]["kind"], "lead");
    let last = a["segments"].as_array().unwrap().last().unwrap()["offset"].as_f64().unwrap();
    assert!((last - 17.833).abs() < 0.05, "credits offset {last}");
}

/// Southpaw's donor with 20 s removed at donor 30:00 and 15 s of noise inserted at donor 66:40
/// (original timeline): a forward jump with a gap, then a backward step.
#[test]
#[ignore]
fn synthetic_cut_and_insert_are_found() {
    let (Some(t), Some(d)) = (media("Southpaw_EN.mp4"), media("Southpaw_DE.mp4")) else { return };
    let dir = std::env::temp_dir().join(format!("driftless-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let cut = dir.join("cut_DE.flac");
    let ok = Command::new("ffmpeg")
        .args(["-nostdin", "-v", "error", "-y", "-i"])
        .arg(&d)
        .args(["-f", "lavfi", "-t", "15", "-i", "anoisesrc=c=pink:a=0.05:r=44100,aformat=channel_layouts=stereo"])
        .args([
            "-filter_complex",
            "[0:a]aresample=async=1:first_pts=0,asplit=3[a][b][c];[a]atrim=0:1800,asetpts=N/SR/TB[p1];\
             [b]atrim=1820:4000,asetpts=N/SR/TB[p2];[c]atrim=4000,asetpts=N/SR/TB[p3];[1:a]asetpts=N/SR/TB[n];\
             [p1][p2][n][p3]concat=n=4:v=0:a=1[out]",
            "-map",
            "[out]",
            "-c:a",
            "flac",
        ])
        .arg(&cut)
        .status()
        .expect("ffmpeg")
        .success();
    assert!(ok, "building the edited donor failed");
    let v = analyze(&t, &cut);
    let _ = std::fs::remove_dir_all(&dir);
    let a = &v["analysis"];
    let gap = a["gaps"].as_array().unwrap().iter().find(|g| g["kind"] == "cut").expect("cut gap").clone();
    let (g0, g1) = (gap["start"].as_f64().unwrap(), gap["end"].as_f64().unwrap());
    // True gap: target 1809.2-1829.1 (20 s / 1.001); it must lie inside the reported one.
    assert!(g0 <= 1809.3 && g1 >= 1829.0, "gap {g0}-{g1}");
    let segs = a["segments"].as_array().unwrap();
    let step = segs.iter().find(|s| (s["start"].as_f64().unwrap() - 4007.06).abs() < 0.5);
    assert!(step.is_some(), "insert step near 4007 s not found");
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
