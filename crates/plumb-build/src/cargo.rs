//! The Cargo adapter: crates and their edges from `cargo metadata`, builds
//! with `cargo build`, and tests with `cargo nextest` (JUnit) when it is
//! installed, or `cargo test` otherwise.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use plumb_protocol::{
    protocol::RunItem,
    tool::{ToolError, ToolResult},
};

use crate::{BuildAdapter, Target};

/// Files at the workspace root that feed every crate's hash.
pub const ROOT_INPUTS: &[&str] = &[
    "Cargo.toml",
    "Cargo.lock",
    "rust-toolchain.toml",
    "rust-toolchain",
    ".cargo/config.toml",
];

/// How tests are run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TestRunner {
    /// `cargo nextest run`, read back from its JUnit report.
    Nextest,
    /// `cargo test`, read back from libtest's human output.
    Libtest,
}

#[derive(Debug, Clone)]
pub struct Cargo {
    root: PathBuf,
    cargo: OsString,
    runner: TestRunner,
}

impl Cargo {
    /// An adapter for the workspace at `root`, using nextest when
    /// `cargo nextest` runs.
    pub fn new(root: impl Into<PathBuf>) -> Cargo {
        let _ = root;
        todo!()
    }

    pub fn with_runner(root: impl Into<PathBuf>, runner: TestRunner) -> Cargo {
        let _ = (root, runner);
        todo!()
    }

    pub fn runner(&self) -> TestRunner {
        self.runner
    }
}

impl BuildAdapter for Cargo {
    fn name(&self) -> &str {
        "cargo"
    }

    fn targets(&self) -> ToolResult<Vec<Target>> {
        todo!()
    }

    fn build(&self, targets: &[String]) -> ToolResult<Vec<RunItem>> {
        let _ = targets;
        todo!()
    }

    fn test(&self, targets: &[String]) -> ToolResult<Vec<RunItem>> {
        let _ = targets;
        todo!()
    }
}

/// Targets from `cargo metadata --format-version 1 --no-deps` output. An
/// edge is a dependency of any kind on another workspace member.
pub fn targets_from_metadata(json: &str) -> ToolResult<Vec<Target>> {
    let _ = json;
    todo!()
}

/// Run items from `cargo test` output for one package. Items are named
/// `<package>::<test>`.
pub fn parse_libtest(package: &str, stdout: &str) -> Vec<RunItem> {
    let _ = (package, stdout);
    todo!()
}

/// The arguments for one `cargo nextest run` over the given crates.
pub fn nextest_args(packages: &[&str], config: &Path) -> Vec<OsString> {
    let _ = (packages, config);
    let _ = ToolError::Internal(String::new());
    todo!()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::TargetKind;
    use plumb_protocol::protocol::ItemOutcome;
    use std::fs;

    /// A two-crate workspace: `app` (a binary) depends on `core` (a library).
    pub(crate) fn workspace(core_test: &str) -> tempfile::TempDir {
        let t = tempfile::tempdir().unwrap();
        let w = |p: &str, c: &str| {
            let p = t.path().join(p);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, c).unwrap();
        };
        w(
            "Cargo.toml",
            "[workspace]\nresolver = \"2\"\nmembers = [\"core\", \"app\"]\n",
        );
        w(
            "core/Cargo.toml",
            "[package]\nname = \"core\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
        );
        w(
            "core/src/lib.rs",
            &format!(
                "pub fn two() -> u32 {{ 2 }}\n\
                 #[cfg(test)]\nmod tests {{\n\
                 #[test]\nfn adds() {{ assert_eq!(super::two(), 2); }}\n\
                 #[test]\nfn other() {{ {core_test} }}\n\
                 #[test]\n#[ignore]\nfn slow() {{}}\n}}\n"
            ),
        );
        w(
            "app/Cargo.toml",
            "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n\
             [dependencies]\ncore = { path = \"../core\" }\n",
        );
        w(
            "app/src/main.rs",
            "fn main() { println!(\"{}\", core::two()); }\n",
        );
        w("app/target/stale", "build output");
        t
    }

    fn rel(root: &Path, p: &Path) -> String {
        p.strip_prefix(root)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/")
    }

    #[test]
    fn reads_crates_kinds_edges_and_inputs_from_cargo_metadata() {
        let t = workspace("");
        let mut targets = Cargo::with_runner(t.path(), TestRunner::Libtest)
            .targets()
            .unwrap();
        targets.sort_by(|a, b| a.id.cmp(&b.id));
        let ids: Vec<_> = targets.iter().map(|t| t.id.as_str()).collect();
        assert_eq!(ids, ["cargo:app", "cargo:core"]);

        let app = &targets[0];
        assert_eq!(app.kind, TargetKind::Binary);
        assert_eq!(app.deps, ["cargo:core"]);
        let inputs: Vec<_> = app.inputs.iter().map(|p| rel(t.path(), p)).collect();
        assert_eq!(inputs, ["Cargo.toml", "app/Cargo.toml", "app/src/main.rs"]);

        let core = &targets[1];
        assert_eq!(core.kind, TargetKind::Library);
        assert!(core.deps.is_empty());
    }

    #[test]
    fn edges_are_workspace_members_of_any_dependency_kind() {
        let t = tempfile::tempdir().unwrap();
        let root = t.path().to_str().unwrap();
        for p in ["a/src/lib.rs", "b/src/lib.rs"] {
            let p = t.path().join(p);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, "").unwrap();
        }
        let json = format!(
            r#"{{"workspace_root":"{root}","packages":[
            {{"name":"a","manifest_path":"{root}/a/Cargo.toml","targets":[{{"kind":["lib"]}}],
              "dependencies":[{{"name":"serde","kind":null}},
                              {{"name":"b","kind":"dev","path":"{root}/b"}}]}},
            {{"name":"b","manifest_path":"{root}/b/Cargo.toml","targets":[{{"kind":["lib"]}}],
              "dependencies":[]}}]}}"#
        );
        let targets = targets_from_metadata(&json).unwrap();
        assert_eq!(targets[0].id, "cargo:a");
        assert_eq!(targets[0].deps, ["cargo:b"]);
    }

    #[test]
    fn junk_metadata_is_a_tool_error() {
        assert!(matches!(
            targets_from_metadata("{"),
            Err(ToolError::Internal(_))
        ));
    }

    #[test]
    fn reads_the_plumb_repo_itself() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let root = root.canonicalize().unwrap();
        let targets = Cargo::with_runner(&root, TestRunner::Libtest)
            .targets()
            .unwrap();
        let find = |id: &str| targets.iter().find(|t| t.id == id).unwrap();
        let cli = find("cargo:plumb");
        assert_eq!(cli.kind, TargetKind::Binary);
        assert!(cli.deps.contains(&"cargo:plumb-daemon".to_string()));
        let build = find("cargo:plumb-build");
        assert!(build.deps.contains(&"cargo:plumb-protocol".to_string()));
        let inputs: Vec<_> = build.inputs.iter().map(|p| rel(&root, p)).collect();
        assert!(inputs.contains(&"crates/plumb-build/src/lib.rs".to_string()));
        assert!(inputs.contains(&"Cargo.lock".to_string()));
        assert!(inputs.iter().all(|p| !p.starts_with("target/")));
    }

    #[test]
    fn reads_libtest_output() {
        let out = "\
running 4 tests
test tests::adds ... ok
test tests::slow ... ignored
test tests::panics - should panic ... ok
test tests::other ... FAILED

failures:

---- tests::other stdout ----

thread 'tests::other' (123) panicked at src/lib.rs:5:20:
assertion `left == right` failed
  left: 1
 right: 2
note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace


failures:
    tests::other

test result: FAILED. 2 passed; 1 failed; 1 ignored; 0 measured; 0 filtered out; finished in 0.00s

running 1 test
test src/lib.rs - two (line 3) ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
";
        let items = parse_libtest("core", out);
        let got: Vec<_> = items
            .iter()
            .map(|i| (i.name.as_str(), i.outcome, i.reason.as_deref()))
            .collect();
        assert_eq!(
            got,
            [
                ("core::tests::adds", ItemOutcome::Pass, None),
                ("core::tests::slow", ItemOutcome::Skipped, None),
                ("core::tests::panics", ItemOutcome::Pass, None),
                (
                    "core::tests::other",
                    ItemOutcome::Fail,
                    Some("panicked at src/lib.rs:5:20: assertion `left == right` failed")
                ),
                ("core::src/lib.rs - two (line 3)", ItemOutcome::Pass, None),
            ]
        );
    }

    #[test]
    fn nextest_runs_every_test_and_writes_junit() {
        let args: Vec<String> = nextest_args(&["core", "app"], Path::new("/t/nextest.toml"))
            .into_iter()
            .map(|a| a.into_string().unwrap())
            .collect();
        assert_eq!(
            args,
            [
                "nextest",
                "run",
                "--no-fail-fast",
                "--no-tests=pass",
                "--config-file",
                "/t/nextest.toml",
                "--profile",
                "plumb",
                "-p",
                "core",
                "-p",
                "app",
            ]
        );
    }

    #[test]
    fn libtest_runs_report_each_test() {
        let t = workspace("assert_eq!(1, 2);");
        let cargo = Cargo::with_runner(t.path(), TestRunner::Libtest);
        let items = cargo.test(&["cargo:core".into()]).unwrap();
        let got: Vec<_> = items.iter().map(|i| (i.name.as_str(), i.outcome)).collect();
        assert_eq!(
            got,
            [
                ("core::tests::adds", ItemOutcome::Pass),
                ("core::tests::other", ItemOutcome::Fail),
                ("core::tests::slow", ItemOutcome::Skipped),
            ]
        );
    }

    #[test]
    fn a_crate_that_does_not_compile_fails_as_one_item() {
        let t = workspace("let x: u32 = \"no\";");
        let cargo = Cargo::with_runner(t.path(), TestRunner::Libtest);
        let items = cargo.test(&["cargo:core".into()]).unwrap();
        assert_eq!(items.len(), 1, "{items:?}");
        assert_eq!(items[0].name, "cargo:core");
        assert_eq!(items[0].outcome, ItemOutcome::Fail);
        assert!(items[0].reason.as_deref().unwrap().contains("error"));
    }

    #[test]
    fn builds_report_one_item_per_crate() {
        let t = workspace("");
        let cargo = Cargo::with_runner(t.path(), TestRunner::Libtest);
        let items = cargo
            .build(&["cargo:core".into(), "cargo:app".into()])
            .unwrap();
        assert!(
            items.iter().all(|i| i.outcome == ItemOutcome::Pass),
            "{items:?}"
        );
        let names: Vec<_> = items.iter().map(|i| i.name.as_str()).collect();
        assert_eq!(names, ["cargo:core", "cargo:app"]);

        fs::write(t.path().join("app/src/main.rs"), "fn main() { nope }").unwrap();
        let items = cargo.build(&["cargo:app".into()]).unwrap();
        assert_eq!(items[0].outcome, ItemOutcome::Fail);
        assert!(items[0].reason.as_deref().unwrap().contains("error"));
    }

    #[test]
    fn a_target_from_another_adapter_is_a_tool_error() {
        let t = workspace("");
        let cargo = Cargo::with_runner(t.path(), TestRunner::Libtest);
        assert!(cargo.build(&["npm:x".into()]).is_err());
    }
}
