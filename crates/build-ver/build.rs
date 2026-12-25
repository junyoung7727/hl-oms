//! Sets `BUILD_VER` (src/lib.rs). A commit or a change to a tracked source
//! file runs it again.

use std::process::Command;

fn git(args: &[&str]) -> Option<String> {
    let out = Command::new("git").args(args).output().ok()?;
    let text = String::from_utf8(out.stdout).ok()?;
    out.status.success().then(|| text.trim().to_string())
}

fn main() {
    println!("cargo:rerun-if-changed=../../crates");
    println!("cargo:rerun-if-changed=../../contracts");
    println!("cargo:rerun-if-changed=../../Cargo.toml");
    println!("cargo:rerun-if-changed=../../Cargo.lock");
    if let Some(log) = git(&[
        "rev-parse",
        "--path-format=absolute",
        "--git-path",
        "logs/HEAD",
    ]) {
        println!("cargo:rerun-if-changed={log}");
    }
    let changed = git(&["status", "--porcelain", "--untracked-files=no"]);
    let ver = match changed.as_deref() {
        Some("") => git(&["rev-list", "--count", "HEAD"]).unwrap_or_else(|| "0".into()),
        _ => "0".into(),
    };
    println!("cargo:rustc-env=BUILD_VER={ver}");
}
