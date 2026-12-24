//! The checkout that is measured, and the `spul` built from it.

use std::path::{Path, PathBuf};

/// The directory at `path`, in full.
pub fn dir(path: &Path) -> Result<PathBuf, String> {
    path.canonicalize()
        .map_err(|e| format!("cannot open {}: {e}", path.display()))
}

/// The `spul` to measure for the checkout at `repo`: `given`, or its release
/// build.
pub fn release_build(given: Option<PathBuf>, repo: &Path) -> Result<PathBuf, String> {
    let binary = given.unwrap_or_else(|| repo.join("target/release/spul"));
    let binary = binary.canonicalize().map_err(|e| {
        format!(
            "no spul at {}: {e}; build it with --release",
            binary.display()
        )
    })?;
    if binary.ends_with("debug/spul") {
        return Err(
            "a debug build is slower than what people run: build spul with --release".into(),
        );
    }
    Ok(binary)
}

/// The full name of the commit `repo` is at.
pub async fn commit(repo: &Path) -> Result<String, String> {
    said("git", &["rev-parse", "HEAD"], repo).await
}

/// What a command prints, in `dir`.
pub async fn said(command: &str, args: &[&str], dir: &Path) -> Result<String, String> {
    let out = tokio::process::Command::new(command)
        .args(args)
        .current_dir(dir)
        .output()
        .await
        .map_err(|e| format!("cannot run {command}: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "{command} {}: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}
