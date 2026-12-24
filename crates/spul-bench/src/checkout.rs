//! The checkout that is measured, and the `spul` built from it.

use std::path::{Path, PathBuf};

/// The directory at `path`, in full.
pub fn dir(path: &Path) -> Result<PathBuf, String> {
    path.canonicalize()
        .map(plain)
        .map_err(|e| format!("cannot open {}: {e}", path.display()))
}

/// A path in full as people write it. Windows gives `\\?\C:\repo`, in which
/// cmd.exe, and so npm, cannot run.
fn plain(path: PathBuf) -> PathBuf {
    match path.to_str().and_then(|p| p.strip_prefix(r"\\?\")) {
        Some(rest) if !rest.starts_with("UNC") => rest.into(),
        _ => path,
    }
}

/// The `spul` to measure for the checkout at `repo`: `given`, or its release
/// build.
pub fn release_build(given: Option<PathBuf>, repo: &Path) -> Result<PathBuf, String> {
    let binary = given.unwrap_or_else(|| {
        repo.join("target/release/spul")
            .with_extension(std::env::consts::EXE_EXTENSION)
    });
    let binary = binary.canonicalize().map(plain).map_err(|e| {
        format!(
            "no spul at {}: {e}; build it with --release",
            binary.display()
        )
    })?;
    if binary.with_extension("").ends_with("debug/spul") {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_is_as_people_write_it() {
        let plain = |path: &str| plain(path.into()).display().to_string();
        assert_eq!(plain(r"\\?\C:\repo"), r"C:\repo");
        assert_eq!(plain(r"\\?\UNC\host\repo"), r"\\?\UNC\host\repo");
        assert_eq!(plain("/repo"), "/repo");
    }

    #[test]
    fn a_debug_build_is_refused_and_a_release_build_is_found() {
        let repo = tempfile::tempdir().unwrap();
        let at = |kind: &str| {
            let name = format!("spul{}", std::env::consts::EXE_SUFFIX);
            repo.path().join("target").join(kind).join(name)
        };
        for kind in ["debug", "release"] {
            std::fs::create_dir_all(at(kind).parent().unwrap()).unwrap();
            std::fs::write(at(kind), "").unwrap();
        }
        let error = release_build(Some(at("debug")), repo.path()).unwrap_err();
        assert!(error.contains("--release"), "{error}");
        let found = release_build(None, repo.path()).unwrap();
        assert!(found.ends_with(at("release").strip_prefix(repo.path()).unwrap()));
    }
}
