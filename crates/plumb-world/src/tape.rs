//! Where a test's tape lives: `<package>/<tapes.dir>/<suite>/<test>.json`
//! (spec/world.md, "Tapes").

use std::path::{Component, Path, PathBuf};

use crate::WorldError;

/// The tapes directory when `[world]` names none.
pub const DEFAULT_TAPES_DIR: &str = "tapes";

/// The path of a test's tape. `package` is the directory of the package
/// that owns the test (such as `e2e`), `tapes_dir` is `tapes.dir` (`tapes`
/// when `None`), `suite` the suite file's path within the package (such as
/// `suite/runs.test.ts`) and `test` the test's name.
pub fn tape_path(
    package: &Path,
    tapes_dir: Option<&str>,
    suite: &str,
    test: &str,
) -> Result<PathBuf, WorldError> {
    let dir = tapes_dir.unwrap_or(DEFAULT_TAPES_DIR);
    let inside = |p: &str| {
        Path::new(p)
            .components()
            .all(|c| matches!(c, Component::Normal(_) | Component::CurDir))
    };
    if !inside(dir) || !inside(suite) {
        return Err(WorldError::BadTapePath(format!("{dir}/{suite}")));
    }
    let suite = Path::new(suite).with_extension("");
    Ok(package
        .join(tapes_dir.unwrap_or(DEFAULT_TAPES_DIR))
        .join(suite)
        .join(format!("{}.json", file_name(test))))
}

/// A test name as a file name: each character outside `A-Za-z0-9._-`
/// becomes `-`.
pub fn file_name(test: &str) -> String {
    test.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || "._-".contains(c) {
                c
            } else {
                '-'
            }
        })
        .collect()
}

/// Checks that no two tests of a suite record to the same tape. `tests`
/// are the suite's test names; the error names the first clash.
pub fn check_unique<'a>(tests: impl IntoIterator<Item = &'a str>) -> Result<(), WorldError> {
    let mut seen: std::collections::HashMap<String, &str> = Default::default();
    for test in tests {
        // Lower case, since macOS and Windows file systems ignore case.
        let path = format!("{}.json", file_name(test).to_ascii_lowercase());
        if let Some(first) = seen.get(&path) {
            return Err(WorldError::TapeClash {
                first: (*first).to_owned(),
                second: test.to_owned(),
                path,
            });
        }
        seen.insert(path, test);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tape_sits_beside_its_suite() {
        assert_eq!(
            tape_path(
                Path::new("e2e"),
                None,
                "suite/runs.test.ts",
                "shows two runs"
            ),
            Ok(PathBuf::from(
                "e2e/tapes/suite/runs.test/shows-two-runs.json"
            ))
        );
        assert_eq!(
            tape_path(Path::new("/r/e2e"), Some("recorded"), "net.ts", "a"),
            Ok(PathBuf::from("/r/e2e/recorded/net/a.json"))
        );
    }

    #[test]
    fn only_the_last_extension_of_the_suite_goes() {
        assert_eq!(
            tape_path(Path::new("p"), None, "a.b/c", "t"),
            Ok(PathBuf::from("p/tapes/a.b/c/t.json"))
        );
    }

    #[test]
    fn a_tape_never_leaves_its_package() {
        let bad = |dir: Option<&str>, suite: &str| {
            assert_eq!(
                tape_path(Path::new("e2e"), dir, suite, "t"),
                Err(WorldError::BadTapePath(format!(
                    "{}/{suite}",
                    dir.unwrap_or("tapes")
                ))),
                "{dir:?} {suite}"
            );
        };
        bad(None, "/abs/a.ts");
        bad(None, "../a.ts");
        bad(Some("../../etc"), "a.ts");
        bad(Some("/tmp"), "a.ts");
    }

    #[test]
    fn test_names_keep_only_safe_characters() {
        assert_eq!(
            file_name("network log: 404 (blob)"),
            "network-log--404--blob-"
        );
        assert_eq!(file_name("v1.2_ok-yes"), "v1.2_ok-yes");
        assert_eq!(file_name("café/../x"), "caf--..-x");
    }

    #[test]
    fn names_that_differ_only_in_case_clash() {
        assert_eq!(
            check_unique(["Sign in", "sign in"]),
            Err(WorldError::TapeClash {
                first: "Sign in".into(),
                second: "sign in".into(),
                path: "sign-in.json".into(),
            })
        );
    }

    #[test]
    fn two_tests_on_one_tape_are_a_tool_error() {
        assert_eq!(check_unique(["a b", "a c"]), Ok(()));
        assert_eq!(
            check_unique(["x", "a b", "a?b"]),
            Err(WorldError::TapeClash {
                first: "a b".into(),
                second: "a?b".into(),
                path: "a-b.json".into(),
            })
        );
    }
}
