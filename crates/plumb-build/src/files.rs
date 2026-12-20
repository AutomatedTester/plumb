//! Finding the files that feed a target's hash.

use std::path::{Path, PathBuf};

use plumb_protocol::tool::{ToolError, ToolResult};

/// Directories never walked: build output, dependencies and VCS data.
pub const SKIP_DIRS: &[&str] = &["target", "node_modules", "dist", ".git"];

/// Every file under `dir`, sorted. Skips [`SKIP_DIRS`], hidden entries, and
/// subdirectories holding a `marker` file (another package's root).
pub fn walk(dir: &Path, marker: &str) -> ToolResult<Vec<PathBuf>> {
    let mut out = Vec::new();
    visit(dir, marker, &mut out)?;
    out.sort();
    Ok(out)
}

fn visit(dir: &Path, marker: &str, out: &mut Vec<PathBuf>) -> ToolResult<()> {
    let entries = std::fs::read_dir(dir).map_err(|e| io(dir, e))?;
    for entry in entries {
        let entry = entry.map_err(|e| io(dir, e))?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with('.') {
            continue;
        }
        let path = entry.path();
        let kind = entry.file_type().map_err(|e| io(&path, e))?;
        if kind.is_dir() {
            if SKIP_DIRS.contains(&name.as_ref()) || path.join(marker).is_file() {
                continue;
            }
            visit(&path, marker, out)?;
        } else if kind.is_file() {
            out.push(path);
        }
    }
    Ok(())
}

fn io(path: &Path, e: std::io::Error) -> ToolError {
    ToolError::Internal(format!("cannot read {}: {e}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn walks_sources_and_skips_build_output_hidden_and_nested_packages() {
        let t = tempfile::tempdir().unwrap();
        let root = t.path();
        for f in [
            "Cargo.toml",
            "src/lib.rs",
            "src/deep/mod.rs",
            "tests/it.rs",
            "target/debug/junk",
            "node_modules/x/index.js",
            ".git/config",
            "nested/Cargo.toml",
            "nested/src/lib.rs",
        ] {
            let p = root.join(f);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, "x").unwrap();
        }
        let got: Vec<_> = walk(root, "Cargo.toml")
            .unwrap()
            .into_iter()
            .map(|p| {
                p.strip_prefix(root)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/")
            })
            .collect();
        assert_eq!(
            got,
            ["Cargo.toml", "src/deep/mod.rs", "src/lib.rs", "tests/it.rs"]
        );
    }

    #[test]
    fn build_output_is_skipped_only_at_the_package_root() {
        let t = tempfile::tempdir().unwrap();
        let root = t.path();
        for f in [
            "src/target/mod.rs",
            "tests/fixtures/dist/x.json",
            "dist/out.js",
            ".cargo/config.toml",
            ".git/HEAD",
        ] {
            let p = root.join(f);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, "x").unwrap();
        }
        let got: Vec<_> = walk(root, "Cargo.toml")
            .unwrap()
            .into_iter()
            .map(|p| {
                p.strip_prefix(root)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/")
            })
            .collect();
        assert_eq!(
            got,
            [
                ".cargo/config.toml",
                "src/target/mod.rs",
                "tests/fixtures/dist/x.json"
            ]
        );
    }

    #[cfg(unix)]
    #[test]
    fn follows_symlinked_files() {
        let t = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        fs::write(outside.path().join("real.rs"), "x").unwrap();
        fs::create_dir(t.path().join("src")).unwrap();
        std::os::unix::fs::symlink(outside.path().join("real.rs"), t.path().join("src/link.rs"))
            .unwrap();
        let got = walk(t.path(), "Cargo.toml").unwrap();
        assert_eq!(got, [t.path().join("src/link.rs")]);
    }

    #[test]
    fn a_missing_directory_is_a_tool_error() {
        let t = tempfile::tempdir().unwrap();
        assert!(walk(&t.path().join("nope"), "Cargo.toml").is_err());
    }
}
