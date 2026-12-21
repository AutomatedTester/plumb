//! Which changed functions a node's tests notice going wrong.

use std::{fs, path::Path, path::PathBuf, process::Command, time::Duration};

use plumb_build::{
    driver::Driver,
    impact::{Edits, Reached},
    BuildAdapter, Target, TargetKind,
};
use plumb_gaps::{check, copy::Copy, Changed, Checked, Verdict};
use plumb_protocol::{
    protocol::{ItemOutcome, RunItem, Selection, TestRunParams},
    tool::ToolResult,
};

const APP: &str = "\
log = []
def checked(n):
    return n + 1
def unchecked(n):
    return n + 1
def logs():
    log.append(1)
";

/// `py:app` over `app.py`, whose one test runs `check.py`; and `py:slow`,
/// which depends on it, with `slow.py`. A missing script is a skipped test.
struct Scripts(PathBuf);

impl BuildAdapter for Scripts {
    fn name(&self) -> &str {
        "scripts"
    }
    fn targets(&self) -> ToolResult<Vec<Target>> {
        let target = |id: &str, file: &str, deps: Vec<String>| Target {
            id: id.into(),
            kind: TargetKind::Library,
            inputs: vec![self.0.join(file)],
            deps,
            stamps: vec![],
        };
        Ok(vec![
            target("py:app", "app.py", vec![]),
            target("py:slow", "slow.py", vec!["py:app".into()]),
        ])
    }
    fn build(&self, _: &[String]) -> ToolResult<Vec<RunItem>> {
        Ok(vec![])
    }
    fn test(&self, targets: &[String]) -> ToolResult<Vec<RunItem>> {
        let script = match targets[0].as_str() {
            "py:app" => "check.py",
            _ => "slow.py",
        };
        let out = Command::new("python3")
            .args(["-B", script])
            .current_dir(&self.0)
            .output()
            .unwrap();
        let outcome = match out.status.success() {
            true => ItemOutcome::Pass,
            false => ItemOutcome::Fail,
        };
        Ok(vec![
            RunItem {
                name: format!("{}::works", targets[0]),
                outcome,
                reason: None,
            },
            RunItem {
                name: format!("{}::elsewhere", targets[0]),
                outcome: ItemOutcome::Skipped,
                reason: None,
            },
        ])
    }
}

struct Repo(tempfile::TempDir);

impl Repo {
    fn new(check: &str, slow: &str) -> Repo {
        let dir = tempfile::tempdir().unwrap();
        for (file, text) in [("app.py", APP), ("check.py", check), ("slow.py", slow)] {
            fs::write(dir.path().join(file), text).unwrap();
        }
        Repo(dir)
    }
    fn driver(root: &Path) -> Driver {
        Driver::new(root).with_adapter(Scripts(root.to_path_buf()))
    }
    fn reached(&self) -> Vec<Reached> {
        let edits = Edits {
            files: vec!["app.py".into()],
            config: None,
        };
        Repo::driver(self.0.path()).reached(&edits).unwrap()
    }
    fn test(&self) {
        let params = TestRunParams {
            selection: Selection::All,
            filter: None,
            max_bytes: None,
        };
        Repo::driver(self.0.path()).test(&params).unwrap();
    }
    fn check(&self, budget: Duration) -> Vec<Checked> {
        let changed = [Changed {
            path: "app.py".into(),
            lines: vec![(1, 7)],
        }];
        check(
            self.0.path(),
            &changed,
            &self.reached(),
            budget,
            &Repo::driver,
        )
        .unwrap()
    }
}

const LONG: Duration = Duration::from_secs(600);

fn verdicts(found: Vec<Checked>) -> Vec<(String, Verdict)> {
    found.into_iter().map(|c| (c.name, c.verdict)).collect()
}

#[test]
fn a_function_no_test_checks_is_told_from_one_a_test_does() {
    let repo = Repo::new(
        "import app\nassert app.checked(1) == 2\napp.unchecked(1)\n",
        "",
    );
    repo.test();
    let before = fs::read_to_string(repo.0.path().join("app.py")).unwrap();
    let unnoticed = Verdict::Unnoticed {
        node: "py:app".into(),
        passed: vec!["py:app::works".into(), "py:slow::works".into()],
        skipped: 2,
    };
    assert_eq!(
        verdicts(repo.check(LONG)),
        [
            ("checked".into(), Verdict::Noticed),
            ("unchecked".into(), unnoticed.clone()),
            ("logs".into(), unnoticed),
        ]
    );
    let after = fs::read_to_string(repo.0.path().join("app.py")).unwrap();
    assert_eq!(before, after, "the working tree is never touched");
}

#[test]
fn a_test_of_what_depends_on_it_can_notice_too() {
    let slow = "import app\nassert app.unchecked(1) == 2\n";
    let repo = Repo::new("import app\n", slow);
    repo.test();
    let found = verdicts(repo.check(LONG));
    assert_eq!(found[1], ("unchecked".into(), Verdict::Noticed));
}

#[test]
fn what_cannot_be_told_is_unknown_and_never_unnoticed() {
    let why = |repo: &Repo, budget| match &repo.check(budget)[0].verdict {
        Verdict::Unknown { why, .. } => why.clone(),
        other => panic!("{other:?}"),
    };
    let repo = Repo::new("import app\n", "");
    assert!(why(&repo, LONG).contains("not passed on this code"));
    repo.test();
    assert!(why(&repo, Duration::ZERO).contains("were up"));

    // Passes here and fails in the copy: failing there says nothing.
    let here = repo.0.path().canonicalize().unwrap();
    let only_here = format!("import os\nassert os.getcwd() == {here:?}\n");
    fs::write(repo.0.path().join("check.py"), only_here).unwrap();
    repo.test();
    assert!(why(&repo, LONG).contains("fail in a copy"));
}

#[cfg(unix)]
#[test]
fn a_copy_keeps_workspace_links_inside_it_and_leaves_out_the_cargo_target() {
    let dir = tempfile::tempdir().unwrap();
    let at = |p: &str| dir.path().join(p);
    for d in [
        "lib",
        "node_modules/@own",
        "node_modules/dep",
        "target/plumb",
        ".git",
    ] {
        fs::create_dir_all(at(d)).unwrap();
    }
    fs::write(at("lib/main.js"), "here").unwrap();
    fs::write(at("node_modules/dep/index.js"), "dep").unwrap();
    std::os::unix::fs::symlink("../../lib", at("node_modules/@own/lib")).unwrap();
    let copy = Copy::of(dir.path()).unwrap();
    copy.write("lib/main.js", "wrong").unwrap();
    let read = |p: &str| fs::read_to_string(copy.root().join(p)).unwrap();
    assert_eq!(read("node_modules/@own/lib/main.js"), "wrong");
    assert_eq!(read("node_modules/dep/index.js"), "dep");
    assert_eq!(fs::read_to_string(at("lib/main.js")).unwrap(), "here");
    assert!(!copy.root().join("target").exists() && !copy.root().join(".git").exists());
}
