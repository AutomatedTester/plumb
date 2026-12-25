//! One result per test from Vitest and Jest, whatever script starts them and
//! with nothing to set up in the project.
//!
//! Both write a report in the same form, Jest's `--json`, when asked to on
//! their command line. Spul does not see that command line: it is inside a
//! `test` script, which can run several tools or another script. So a module
//! that every node process in the script loads first adds the flags when the
//! process is one of them. `ng test`, Angular's way to run Vitest, takes them
//! by other names.

use std::path::Path;

use serde::Deserialize;
use spul_protocol::{
    protocol::{ItemOutcome, RunItem},
    tool::{ToolError, ToolResult},
};

/// Adds the flags, each run's report being a file of its own in `DIR`. A
/// command line that already says where to write a report is left alone, as
/// both take one place only: its package then passes or fails as a whole.
pub(crate) const ASK: &str = r#"import { randomUUID } from "node:crypto";
import { readFileSync, realpathSync } from "node:fs";
import { join } from "node:path";
import { isMainThread } from "node:worker_threads";
const DIR = __DIR__;

const file = () => join(DIR, `${process.pid}-${randomUUID()}.json`);
const has = (args, ...flags) => args.some((a) => flags.some((f) => a === f || a.startsWith(`${f}=`) || a.startsWith(`${f}.`)));

const vitest = (args) => {
  const command = args.find((a) => !a.startsWith("-"));
  if (["bench", "init", "list"].includes(command) || has(args, "--outputFile", "--output-file")) return [];
  const own = has(args, "--reporter") ? [] : ["--reporter=default"];
  return [...own, "--reporter=json", `--outputFile.json=${file()}`];
};

const jest = (args) => {
  if (has(args, "--json", "--outputFile", "--listTests", "--showConfig", "--init")) return [];
  return ["--json", `--outputFile=${file()}`];
};

// Several projects would write to one file, and Karma has no such reporter.
const angular = (args) => {
  if (!["test", "t"].includes(args[0]) || has(args, "--reporters", "--output-file", "--outputFile")) return [];
  const { projects } = JSON.parse(readFileSync("angular.json", "utf8"));
  const tests = Object.values(projects).map((p) => (p.architect ?? p.targets)?.test).filter(Boolean);
  const [test] = tests;
  if (tests.length !== 1 || !test.builder.endsWith(":unit-test")) return [];
  const options = [test.options, ...Object.values(test.configurations ?? {})];
  if (options.some((o) => o?.runner === "karma" || o?.outputFile)) return [];
  return ["--reporters=default", "--reporters=json", `--output-file=${file()}`];
};

const RUNNERS = [
  [/[\\/]vitest[\\/]vitest\.mjs$/, vitest],
  [/[\\/]jest(-cli)?[\\/]bin[\\/]jest\.js$/, jest],
  [/[\\/]@angular[\\/]cli[\\/]bin[\\/]ng\.js$/, angular],
];

if (isMainThread && process.argv[1]) {
  try {
    const program = realpathSync(process.argv[1]);
    const runner = RUNNERS.find(([is]) => is.test(program));
    if (runner) {
      const args = process.argv.slice(2);
      const end = args.indexOf("--");
      process.argv.splice(end < 0 ? process.argv.length : end + 2, 0, ...runner[1](args));
    }
  } catch {
    // Not one of them, or not set up as they are: it runs as it would.
  }
}
"#;

/// The report both write.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Report {
    #[serde(default)]
    test_results: Vec<TestFile>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TestFile {
    /// Its path.
    name: String,
    #[serde(default)]
    status: String,
    #[serde(default)]
    message: Option<String>,
    #[serde(default)]
    assertion_results: Vec<Test>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Test {
    #[serde(default)]
    ancestor_titles: Vec<String>,
    title: String,
    status: String,
    #[serde(default)]
    failure_messages: Option<Vec<String>>,
}

/// The tests of `package`, at `dir`, in a report. Each is named
/// `<package>::<file> > <suite> > <test>`: unlike `node:test`'s, tests here
/// are told apart by their file, and two files often have a test of one name.
pub(crate) fn parse(report: &str, package: &str, dir: &Path) -> ToolResult<Vec<RunItem>> {
    let report: Report = serde_json::from_str(report)
        .map_err(|e| ToolError::Internal(format!("unreadable test report: {e}")))?;
    let real = dir.canonicalize().ok();
    let mut items = Vec::new();
    for file in report.test_results {
        let path = Path::new(&file.name);
        let path = [Some(dir), real.as_deref()]
            .into_iter()
            .flatten()
            .find_map(|dir| path.strip_prefix(dir).ok())
            .unwrap_or(path);
        let path = path.to_string_lossy().replace('\\', "/");
        let before = items.len();
        for test in file.assertion_results {
            let outcome = match test.status.as_str() {
                "passed" => ItemOutcome::Pass,
                "failed" => ItemOutcome::Fail,
                _ => ItemOutcome::Skipped,
            };
            let mut name = vec![path.clone()];
            name.extend(test.ancestor_titles.into_iter().filter(|t| !t.is_empty()));
            name.push(test.title);
            let why = test.failure_messages.unwrap_or_default();
            items.push(RunItem {
                name: format!("{package}::{}", name.join(" > ")),
                outcome,
                reason: match outcome {
                    ItemOutcome::Fail => Some(reason(why.first().map_or("", String::as_str))),
                    ItemOutcome::Skipped if test.status == "todo" => Some("todo".into()),
                    _ => None,
                },
            });
        }
        // One that did not load has no tests to fail, or an error outside them.
        let failed = items[before..]
            .iter()
            .any(|i| i.outcome == ItemOutcome::Fail);
        if file.status == "failed" && !failed {
            items.push(RunItem {
                name: format!("{package}::{path}"),
                outcome: ItemOutcome::Fail,
                reason: Some(reason(file.message.as_deref().unwrap_or_default())),
            });
        }
    }
    Ok(items)
}

/// What an error says, up to its stack, on one line and without its colours.
fn reason(message: &str) -> String {
    let plain = uncoloured(message);
    let lines = plain.lines().map(str::trim);
    let said: Vec<&str> = lines
        .filter(|l| !l.is_empty() && !l.starts_with('●'))
        .take_while(|l| !l.starts_with("at "))
        .collect();
    let said = said.join(" ");
    match said.char_indices().nth(400) {
        _ if said.is_empty() => "failed".into(),
        Some((end, _)) => format!("{}…", &said[..end]),
        None => said,
    }
}

pub(crate) fn uncoloured(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(at) = rest.find("\u{1b}[") {
        out.push_str(&rest[..at]);
        let code = &rest[at + 2..];
        let end = code.find(|c: char| c.is_ascii_alphabetic());
        rest = end.map_or("", |end| &code[end + 1..]);
    }
    out + rest
}
