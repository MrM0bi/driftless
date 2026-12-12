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
    let a = &v["analyses"][0];
    assert_eq!(a["speed"]["exact"]["num"], 1001);
    assert_eq!(a["speed"]["exact"]["den"], 1000);
    // Known ground truth: ~10.93-10.98 s at the start, steps of up to ~90 ms later on.
    let first = a["segments"][0]["offset"].as_f64().unwrap();
    assert!((10.93..=11.0).contains(&first), "first segment offset {first}");
    assert!(a["segments"].as_array().unwrap().len() >= 3, "edit steps not found");
    assert!(a["stats"]["within_tolerance"].as_f64().unwrap() >= 0.95);
    assert!(a["stats"]["p95_abs_ms"].as_f64().unwrap() <= 20.0);
    assert_eq!(v["plan"]["donors"][0]["audio"][0]["language"], "ger");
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
    let a = &v["analyses"][0];
    let gap = a["gaps"].as_array().unwrap().iter().find(|g| g["kind"] == "cut").expect("cut gap").clone();
    let (g0, g1) = (gap["start"].as_f64().unwrap(), gap["end"].as_f64().unwrap());
    // True gap: target 1809.2-1829.1 (20 s / 1.001); it must lie inside the reported one.
    assert!(g0 <= 1809.3 && g1 >= 1829.0, "gap {g0}-{g1}");
    let segs = a["segments"].as_array().unwrap();
    let step = segs.iter().find(|s| (s["start"].as_f64().unwrap() - 4007.06).abs() < 0.5);
    let starts: Vec<f64> = segs.iter().map(|s| s["start"].as_f64().unwrap()).collect();
    assert!(step.is_some(), "insert step near 4007 s not found: segments start at {starts:?}");
}

#[test]
#[ignore]
fn wild_robot_audio_is_same_speed_despite_fps_flag() {
    let (Some(t), Some(d)) = (media("The Wild Robot_(2024)_WEBDL-2160p.mkv"), media("The Wild Robot_DE.mp4")) else {
        return;
    };
    let v = analyze(&t, &d);
    let a = &v["analyses"][0];
    // The donor is flagged 24 fps but its audio runs at the target's speed.
    assert_eq!(a["speed"]["exact"]["num"], 1);
    let off = a["offset"].as_f64().unwrap();
    assert!((-0.05..=0.0).contains(&off), "offset {off}");
    assert!(a["stats"]["within_tolerance"].as_f64().unwrap() >= 0.95);
}

/// 20 s removed from the donor's picture *and* sound inside a dialogue scene: the audio alone can
/// place the gap only to about ±14 s, the picture to a frame.
#[test]
#[ignore]
fn cut_scene_is_placed_by_the_picture() {
    let (Some(t), Some(d)) = (media("Southpaw_EN.mp4"), media("Southpaw_DE.mp4")) else { return };
    let dir = std::env::temp_dir().join(format!("driftless-vtest-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let cut = dir.join("videocut_DE.mkv");
    let ok = Command::new("ffmpeg")
        .args(["-nostdin", "-v", "error", "-y", "-i"])
        .arg(&d)
        .args([
            "-filter_complex",
            "[0:v]split=2[v0][v1];[v0]trim=0:1800,setpts=PTS-STARTPTS[va];[v1]trim=1820,setpts=PTS-STARTPTS[vb];\
             [va][vb]concat=n=2:v=1:a=0,scale=480:-2[v];[0:a]aresample=async=1:first_pts=0,asplit=2[a0][a1];\
             [a0]atrim=0:1800,asetpts=N/SR/TB[aa];[a1]atrim=1820,asetpts=N/SR/TB[ab];[aa][ab]concat=n=2:v=0:a=1[a]",
            "-map",
            "[v]",
            "-map",
            "[a]",
            "-c:v",
            "libx264",
            "-preset",
            "ultrafast",
            "-crf",
            "30",
            "-r",
            "24000/1001",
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
    let gaps = v["analyses"][0]["gaps"].as_array().unwrap().clone();
    let g = gaps.iter().find(|g| g["kind"] == "cut" && g["by_video"] == true).expect("a gap placed by the picture");
    // Donor time 1800 s maps to target 1800/1.001 + 10.975 = 1809.18 s; the removed 20 s are
    // 19.98 s on the target.
    let (g0, g1) = (g["start"].as_f64().unwrap(), g["end"].as_f64().unwrap());
    assert!((g0 - 1809.18).abs() < 0.1, "gap starts at {g0}");
    assert!((g1 - g0 - 19.98).abs() < 0.05, "gap length {}", g1 - g0);
    // The credits move only in the audio: that gap keeps the audio placement.
    assert!(gaps.iter().any(|g| g["kind"] == "cut" && g["by_video"] == false && g["start"].as_f64().unwrap() > 7000.0));
}
