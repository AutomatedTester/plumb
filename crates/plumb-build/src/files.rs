//! Finding the files that feed a target's hash.

use std::path::{Path, PathBuf};

use plumb_protocol::tool::{ToolError, ToolResult};

/// Directories never walked: build output, dependencies and VCS data.
pub const SKIP_DIRS: &[&str] = &["target", "node_modules", "dist", ".git"];

/// Every file under `dir`, sorted. Skips [`SKIP_DIRS`], hidden entries, and
/// subdirectories holding a `marker` file (another package's root).
pub fn walk(dir: &Path, marker: &str) -> ToolResult<Vec<PathBuf>> {
    let _ = (dir, marker);
    let _ = ToolError::Internal(String::new());
    todo!()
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
            ".hidden/file",
            ".env",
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
    fn a_missing_directory_is_a_tool_error() {
        let t = tempfile::tempdir().unwrap();
        assert!(walk(&t.path().join("nope"), "Cargo.toml").is_err());
    }
}
