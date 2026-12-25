//! One result per test from Vitest and Jest, with nothing set up in the
//! project. The runners here are stand-ins at the paths the real ones have,
//! which write what they were asked to as those do.

use std::fs;
use std::path::Path;

use spul_build::{npm::Npm, BuildAdapter};
use spul_protocol::protocol::ItemOutcome::{self, Fail, Pass, Skipped};
use tempfile::TempDir;

/// Writes `report`, with `{dir}` for the package, where its command line says
/// the JSON report goes, and its command line to `args`.
fn runner(flag: &str, report: &str) -> String {
    format!(
        r#"
import {{ appendFileSync, writeFileSync }} from "node:fs";
const args = process.argv.slice(2);
appendFileSync("args", JSON.stringify(args.map((a) => a.replace(/=.*[\\/][^\\/]*\.json$/, "=FILE"))) + "\n");
const to = args.find((a) => a.startsWith("{flag}="))?.slice("{flag}=".length);
const report = {report:?}.replaceAll("{{dir}}", JSON.stringify(process.cwd()).slice(1, -1));
if (to) writeFileSync(to, report);
process.exit(report.includes('"failed"') ? 1 : 0);
"#
    )
}

fn app(script: &str, files: &[(&str, &str)]) -> TempDir {
    let t = tempfile::tempdir().unwrap();
    let manifest =
        serde_json::json!({ "name": "app", "type": "module", "scripts": { "test": script } });
    let manifest = manifest.to_string();
    for (path, text) in files.iter().chain(&[("package.json", manifest.as_str())]) {
        let path = t.path().join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    t
}

fn results(root: &Path) -> Vec<(String, ItemOutcome, Option<String>)> {
    let items = Npm::new(root).test(&["npm:app".into()]).unwrap();
    let items = items.into_iter();
    items.map(|i| (i.name, i.outcome, i.reason)).collect()
}

fn args(root: &Path) -> Vec<String> {
    let text = fs::read_to_string(root.join("args")).unwrap();
    text.lines().map(str::to_string).collect()
}

const VITEST: &str = "node_modules/vitest/vitest.mjs";
const JEST: &str = "node_modules/jest/bin/jest.js";
const NG: &str = "node_modules/@angular/cli/bin/ng.js";

const PASSES: &str = r#"{"testResults":[{"name":"{dir}/src/cart.test.ts","status":"passed","message":"",
  "assertionResults":[{"ancestorTitles":["cart","empty"],"title":"adds","status":"passed","failureMessages":[]}]}]}"#;

#[test]
fn vitest_reports_each_test_by_its_file_and_suites() {
    let report = r#"{"testResults":[
      {"name":"{dir}/src/cart.test.ts","status":"failed","message":"","assertionResults":[
        {"ancestorTitles":["cart"],"title":"adds","status":"passed","failureMessages":[]},
        {"ancestorTitles":[],"title":"totals","status":"failed","failureMessages":["AssertionError: expected 1 to be 2 // Object.is equality\n    at /x/cart.test.ts:3:4\n"]},
        {"ancestorTitles":["cart"],"title":"later","status":"skipped","failureMessages":[]},
        {"ancestorTitles":["cart"],"title":"one day","status":"todo"}]},
      {"name":"{dir}/src/pay.test.ts","status":"failed","message":"Failed to resolve import \"./card\"","assertionResults":[]}]}"#;
    let t = app(
        &format!("node {VITEST} run"),
        &[(VITEST, &runner("--outputFile.json", report))],
    );
    let said = |s: &str| Some(s.to_string());
    assert_eq!(
        results(t.path()),
        [
            ("app::src/cart.test.ts > cart > adds".into(), Pass, None),
            ("app::src/cart.test.ts > cart > later".into(), Skipped, None),
            (
                "app::src/cart.test.ts > cart > one day".into(),
                Skipped,
                said("todo")
            ),
            (
                "app::src/cart.test.ts > totals".into(),
                Fail,
                said("AssertionError: expected 1 to be 2 // Object.is equality")
            ),
            (
                "app::src/pay.test.ts".into(),
                Fail,
                said("Failed to resolve import \"./card\"")
            ),
        ]
    );
    assert_eq!(
        args(t.path()),
        [r#"["run","--reporter=default","--reporter=json","--outputFile.json=FILE"]"#]
    );
}

#[test]
fn jest_s_errors_read_in_one_line_without_colours() {
    let report = r#"{"testResults":[
      {"name":"{dir}/a.test.js","status":"failed","message":"","assertionResults":[
        {"ancestorTitles":[],"title":"adds","status":"failed","failureMessages":["Error: \u001b[2mexpect(\u001b[22mreceived\u001b[2m)\u001b[22m\n\nExpected: \u001b[32m3\u001b[39m\nReceived: \u001b[31m2\u001b[39m\n    at Object.<anonymous> (a.test.js:1:2)"]}]},
      {"name":"{dir}/b.test.js","status":"failed","message":"  ● Test suite failed to run\n\n    Cannot find module './nope'\n","assertionResults":[]}]}"#;
    let t = app(
        &format!("node {JEST} -- src"),
        &[(JEST, &runner("--outputFile", report))],
    );
    let found = results(t.path());
    assert_eq!(found[0].0, "app::a.test.js > adds");
    assert_eq!(
        found[0].2.as_deref(),
        Some("Error: expect(received) Expected: 3 Received: 2")
    );
    assert_eq!(found[1].0, "app::b.test.js");
    assert_eq!(found[1].2.as_deref(), Some("Cannot find module './nope'"));
    // Before the `--`, after which everything is a pattern.
    assert_eq!(
        args(t.path()),
        [r#"["--json","--outputFile=FILE","--","src"]"#]
    );
}

#[test]
fn each_runner_a_script_starts_reports_and_so_does_node_s_own() {
    let t = app(
        &format!("node {VITEST} run && node {JEST} && node --test"),
        &[
            (VITEST, &runner("--outputFile.json", PASSES)),
            (
                JEST,
                &runner("--outputFile", &PASSES.replace("cart.test", "jest")),
            ),
            (
                "n.test.js",
                "import test from 'node:test';\ntest('node', () => {});\n",
            ),
        ],
    );
    let names: Vec<_> = results(t.path()).into_iter().map(|r| r.0).collect();
    assert_eq!(
        names,
        [
            "app::node",
            "app::src/cart.test.ts > cart > empty > adds",
            "app::src/jest.ts > cart > empty > adds",
        ]
    );
}

#[test]
fn a_command_line_that_says_where_its_report_goes_is_left_alone() {
    let own = "--reporter=junit --outputFile=out.xml";
    let t = app(
        &format!("node {VITEST} run {own}"),
        &[(VITEST, &runner("--outputFile.json", PASSES))],
    );
    assert_eq!(results(t.path()), [("npm:app".into(), Pass, None)]);
    assert_eq!(
        args(t.path()),
        [r#"["run","--reporter=junit","--outputFile=out.xml"]"#]
    );
}

#[test]
fn a_reporter_the_command_line_names_stays_the_only_other() {
    let t = app(
        &format!("node {VITEST} --reporter=verbose"),
        &[(VITEST, &runner("--outputFile.json", PASSES))],
    );
    results(t.path());
    assert_eq!(
        args(t.path()),
        [r#"["--reporter=verbose","--reporter=json","--outputFile.json=FILE"]"#]
    );
}

#[test]
fn angular_s_tests_report_when_vitest_runs_them() {
    let ng = |test: &str| {
        let workspace = format!(r#"{{"projects":{{"shop":{{"architect":{{"test":{test}}}}}}}}}"#);
        app(
            &format!("node {NG} test"),
            &[
                (NG, &runner("--output-file", PASSES)),
                ("angular.json", &workspace),
            ],
        )
    };
    let t = ng(r#"{"builder":"@angular/build:unit-test"}"#);
    assert_eq!(
        results(t.path())[0].0,
        "app::src/cart.test.ts > cart > empty > adds"
    );
    assert_eq!(
        args(t.path()),
        [r#"["test","--reporters=default","--reporters=json","--output-file=FILE"]"#]
    );
    for karma in [
        r#"{"builder":"@angular/build:unit-test","options":{"runner":"karma"}}"#,
        r#"{"builder":"@angular/build:karma"}"#,
    ] {
        let t = ng(karma);
        assert_eq!(results(t.path()), [("npm:app".into(), Pass, None)]);
        assert_eq!(args(t.path()), [r#"["test"]"#]);
    }
}
