//! Windows: embed the app icon (assets/icon/driftless.ico) as the .exe's icon resource. Compiled with
//! `zig rc`, which the Windows build (scripts/windows-build.sh, cargo-zigbuild) has on PATH; without
//! it the .exe simply has no icon.
use std::{env, path::PathBuf, process::Command};

fn main() {
    let ico = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap()).join("../../assets/icon/driftless.ico");
    println!("cargo:rerun-if-changed={}", ico.display());
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let out = PathBuf::from(env::var("OUT_DIR").unwrap());
    let (rc, res) = (out.join("icon.rc"), out.join("icon.res"));
    let ico = ico.canonicalize().unwrap().to_string_lossy().replace('\\', "/");
    std::fs::write(&rc, format!("1 ICON \"{ico}\"\n")).unwrap();
    let compiled = Command::new("zig").arg("rc").arg("/fo").arg(&res).arg("--").arg(&rc).status();
    if compiled.is_ok_and(|s| s.success()) {
        println!("cargo:rustc-link-arg-bins={}", res.display());
    } else {
        println!("cargo:warning=`zig rc` not found: the .exe gets no icon");
    }
}
