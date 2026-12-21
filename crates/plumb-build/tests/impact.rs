//! What a change reaches in the build graph, and in what order.

use std::{fs, path::PathBuf, time::Duration};

use plumb_build::{
    driver::Driver,
    files,
    impact::{Edits, Reached},
    BuildAdapter, Target, TargetKind, Timed,
};
use plumb_protocol::{
    protocol::{ItemOutcome, RunItem, Selection, TestRunParams},
    tool::ToolResult,
};

/// Fixed targets, each with one passing test, except those named
/// `untested`.
struct Fake {
    targets: Vec<Target>,
}

impl BuildAdapter for Fake {
    fn name(&self) -> &str {
        "fake"
    }
    fn targets(&self) -> ToolResult<Vec<Target>> {
        Ok(self.targets.clone())
    }
    fn build(&self, _: &[String]) -> ToolResult<Vec<RunItem>> {
        Ok(vec![])
    }
    fn test(&self, targets: &[String]) -> ToolResult<Vec<RunItem>> {
        Ok(targets
            .iter()
            .filter(|t| !t.contains("untested"))
            .map(|t| RunItem {
                name: format!("{t}::works"),
                outcome: ItemOutcome::Pass,
                reason: None,
            })
            .collect())
    }
    fn test_timed_nodes(&self, nodes: &[&[String]], _: &[&str]) -> Vec<Timed> {
        nodes
            .iter()
            .map(|n| {
                // `slow` takes a minute, `mystery` cannot tell.
                let took = match n[0].as_str() {
                    "x:slow" => Some(Duration::from_secs(60)),
                    "x:mystery" => None,
                    _ => Some(Duration::from_millis(5)),
                };
                (self.test(n), took)
            })
            .collect()
    }
}

struct Repo(tempfile::TempDir);

impl Repo {
    fn new() -> Repo {
        Repo(tempfile::tempdir().unwrap())
    }
    fn write(&self, path: &str, text: &str) {
        let path = self.0.path().join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    /// Targets given as `(name, deps)`, each over `<name>/a`.
    fn driver(&self, targets: &[(&str, &[&str])]) -> Driver {
        let targets = targets
            .iter()
            .map(|(name, deps)| {
                if !self.0.path().join(name).exists() {
                    self.write(&format!("{name}/a"), name);
                }
                Target {
                    id: format!("x:{name}"),
                    kind: TargetKind::Library,
                    inputs: files::walk(&self.0.path().join(name), &[]).unwrap(),
                    deps: deps.iter().map(|d| format!("x:{d}")).collect(),
                    stamps: vec![],
                }
            })
            .collect();
        Driver::new(self.0.path()).with_adapter(Fake { targets })
    }
}

fn edited(names: &[&str]) -> Edits {
    Edits {
        files: names.iter().map(PathBuf::from).collect(),
        config: None,
    }
}

fn ids(found: &[Reached]) -> Vec<&str> {
    found.iter().map(|r| r.node.as_str()).collect()
}

fn run_all(driver: &Driver) {
    driver
        .test(&TestRunParams {
            selection: Selection::Affected,
            filter: None,
            max_bytes: None,
        })
        .unwrap();
}

#[test]
fn a_change_reaches_its_target_and_every_dependent_and_no_other() {
    let repo = Repo::new();
    let driver = repo.driver(&[("lib", &[]), ("app", &["lib"]), ("other", &[])]);
    let found = driver.reached(&edited(&["lib/a"])).unwrap();
    assert_eq!(ids(&found), ["x:app", "x:lib"]);
    assert_eq!(found[0].changes, ["lib/a"], "named through the dependency");
    assert_eq!(found[0].tests, None, "never run here");
    assert!(!found[0].passed);
    assert!(driver.reached(&edited(&["README.md"])).unwrap().is_empty());
    assert!(driver.reached(&Edits::default()).unwrap().is_empty());
}

#[test]
fn the_cheapest_tests_come_first_and_unknown_costs_last() {
    let repo = Repo::new();
    let driver = repo.driver(&[
        ("lib", &[]),
        ("mystery", &["lib"]),
        ("slow", &["lib"]),
        ("untested", &["lib"]),
    ]);
    run_all(&driver);
    let found = driver.reached(&edited(&["lib/a"])).unwrap();
    assert_eq!(ids(&found), ["x:lib", "x:slow", "x:mystery"]);
    assert_eq!(found[1].took, Some(Duration::from_secs(60)));
    assert_eq!(found[1].tests.as_deref().unwrap(), ["x:slow::works"]);
    assert!(found.iter().all(|r| r.passed), "{found:#?}");
}

#[test]
fn a_result_on_other_inputs_is_not_a_pass_of_these() {
    let repo = Repo::new();
    let targets: &[(&str, &[&str])] = &[("lib", &[])];
    run_all(&repo.driver(targets));
    repo.write("lib/a", "edited");
    let found = repo.driver(targets).reached(&edited(&["lib/a"])).unwrap();
    assert!(!found[0].passed);
    assert_eq!(found[0].tests.as_deref().unwrap(), ["x:lib::works"]);
}

#[test]
fn a_removed_file_counts_against_the_targets_around_it() {
    let repo = Repo::new();
    let driver = repo.driver(&[("lib", &[]), ("other", &[])]);
    let found = driver.reached(&edited(&["lib/deep/gone"])).unwrap();
    assert_eq!(ids(&found), ["x:lib"]);
    assert_eq!(found[0].changes, ["lib/deep/gone"]);
    // Nothing is left around it: a removal at the root names nobody.
    assert!(driver.reached(&edited(&["gone"])).unwrap().is_empty());
}

#[test]
fn an_edit_to_plumb_toml_reaches_only_the_targets_it_is_about() {
    let repo = Repo::new();
    let targets: &[(&str, &[&str])] = &[("lib", &[]), ("app", &[]), ("other", &[])];
    let base = "[build.targets.\"x:app\"]\nworld = true\n[world]\nseed = 1\n";
    let edits = |config: Option<&str>| Edits {
        files: vec!["plumb.toml".into()],
        config: config.map(Into::into),
    };
    // A comment changes nothing.
    repo.write("plumb.toml", &format!("# why\n{base}"));
    let same = repo.driver(targets).reached(&edits(Some(base))).unwrap();
    assert!(same.is_empty(), "{same:#?}");
    // The world: only the target whose tests run in it.
    repo.write("plumb.toml", &base.replace("seed = 1", "seed = 2"));
    let world = repo.driver(targets).reached(&edits(Some(base))).unwrap();
    assert_eq!(ids(&world), ["x:app"]);
    assert_eq!(world[0].changes, ["plumb.toml [world]"]);
    // A target's own entry.
    repo.write(
        "plumb.toml",
        &format!("{base}[build.targets.\"x:lib\"]\ndeps = [\"x:other\"]\n"),
    );
    let entry = repo.driver(targets).reached(&edits(Some(base))).unwrap();
    assert_eq!(ids(&entry), ["x:lib"]);
    assert_eq!(entry[0].changes, ["plumb.toml [build.targets.\"x:lib\"]"]);
    // A base with no plumb.toml.
    let new = repo.driver(targets).reached(&edits(None)).unwrap();
    assert_eq!(ids(&new), ["x:lib", "x:app"], "no world before a world");
}
