//! `plumb tapes check`: replays each tape's requests against the real
//! source and reports the responses whose shape drifted (spec/world.md,
//! "Tapes"). The nightly drift job runs it.

use std::path::{Path, PathBuf};

/// Directories never searched for tapes: build output and dependencies.
const SKIPPED: [&str; 3] = ["target", "node_modules", ".git"];

/// The tape files under `paths`: each `.json` file given, and each `.json`
/// file inside a `tapes` directory below each directory given.
pub fn find(paths: &[PathBuf]) -> Vec<PathBuf> {
    let _ = paths;
    Vec::new()
}

/// Checks the tapes under `paths` (the repository when empty) and gives
/// the exit code: 0 when every tape still holds, 1 when one drifted, 3
/// when Plumb could not check.
pub async fn check(root: &Path, paths: Vec<PathBuf>) -> u8 {
    let _ = (root, find(&paths), SKIPPED);
    3
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tapes_are_json_files_inside_tapes_directories() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        for file in [
            "e2e/tapes/suite/runs.test/lists-runs.json",
            "e2e/tapes/suite/a.json",
            "e2e/tapes/notes.md",
            "e2e/fixtures/data.json",
            "node_modules/x/tapes/y.json",
            "target/plumb/tapes/z.json",
            "client/ts/tapes/c.json",
        ] {
            let path = root.join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, "{}").unwrap();
        }
        let found: Vec<_> = find(&[root.to_path_buf()])
            .into_iter()
            .map(|p| p.strip_prefix(root).unwrap().to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            found,
            vec![
                "client/ts/tapes/c.json",
                "e2e/tapes/suite/a.json",
                "e2e/tapes/suite/runs.test/lists-runs.json",
            ]
        );
        let one = root.join("e2e/fixtures/data.json");
        assert_eq!(find(&[one.clone()]), vec![one]);
    }
}
