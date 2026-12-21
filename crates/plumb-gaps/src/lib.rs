//! Changed code no test would notice breaking.
//!
//! Each changed function is corrupted on its own, in a copy of the
//! repository: what it returns comes out wrong, or, when it returns nothing,
//! it does nothing. Then the tests the change reaches run there, cheapest
//! first, until one fails. If none does, no test checks what the function
//! does.
//!
//! Only functions are corrupted, in Python, JavaScript and TypeScript: not
//! code outside functions, and not constructors. Rust is not corrupted yet,
//! and a caller can say so with [`is_rust`].

pub mod copy;
pub mod corrupt;

use std::{
    collections::BTreeMap,
    path::Path,
    time::{Duration, Instant},
};

use copy::Copy;
use corrupt::{Function, Language};
use plumb_build::{driver::Driver, impact::Reached};
use plumb_protocol::{
    protocol::{ItemOutcome, RunItem, Selection, TestRunParams},
    tool::ToolResult,
};

/// A changed file of the repository, and where it changed.
#[derive(Debug, Clone)]
pub struct Changed {
    /// Relative to the repository's root.
    pub path: String,
    /// The first and last line of each change, from 1, as the file is now.
    pub lines: Vec<(usize, usize)>,
}

/// A changed function, and what its tests made of it when it went wrong.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Checked {
    pub path: String,
    pub name: String,
    pub line: usize,
    /// Whether it returns a value, so that is what was wrong; otherwise it
    /// did nothing.
    pub returns: bool,
    pub verdict: Verdict,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    /// A test failed.
    Noticed,
    /// Every test that ran passed: these, and this many were skipped. The
    /// first is the node of the first of them.
    Unnoticed {
        node: String,
        passed: Vec<String>,
        skipped: usize,
    },
    /// Why it cannot be told, about this node.
    Unknown { node: String, why: String },
}

pub fn is_rust(path: &str) -> bool {
    path.ends_with(".rs")
}

/// Whether a file is a test, by the names test runners look for: to corrupt
/// a test says nothing of the code.
fn is_test(path: &str) -> bool {
    let (dirs, file) = path.rsplit_once('/').unwrap_or(("", path));
    let stem = file.split('.').next().unwrap_or(file);
    dirs.split('/')
        .any(|d| matches!(d, "test" | "tests" | "__tests__"))
        || stem.starts_with("test_")
        || stem.ends_with("_test")
        || stem == "conftest"
        || [".test.", ".spec.", ".e2e.", ".component."]
            .iter()
            .any(|m| file.contains(m))
}

/// What one node's tests did in the copy.
enum Ran {
    Passed {
        passed: Vec<String>,
        skipped: usize,
    },
    Failed,
    /// They could not tell.
    Broken(String),
}

/// Corrupts each function `changed` touches and says whether the tests of
/// the nodes it reaches notice. `open` makes the driver for the copy.
/// Functions not reached before `budget` is spent are unknown.
pub fn check(
    root: &Path,
    changed: &[Changed],
    reached: &[Reached],
    budget: Duration,
    open: &dyn Fn(&Path) -> Driver,
) -> ToolResult<Vec<Checked>> {
    let start = Instant::now();
    let mut out = Vec::new();
    // Made when first needed, as is each node's run on the code as it is.
    let mut copy: Option<(Copy, Driver)> = None;
    let mut sound: BTreeMap<&str, Result<(), String>> = BTreeMap::new();
    for file in changed {
        let Some(language) = Language::of(&file.path).filter(|_| !is_test(&file.path)) else {
            continue;
        };
        // Cheapest first, as `reached` is.
        let nodes: Vec<&Reached> = reached
            .iter()
            .filter(|n| n.changes.contains(&file.path))
            .collect();
        // No test reaches it, or it is gone.
        let Ok(source) = std::fs::read_to_string(root.join(&file.path)) else {
            continue;
        };
        if nodes.is_empty() {
            continue;
        }
        let found = corrupt::functions(language, &source, &file.lines).unwrap_or_default();
        for function in found {
            let spent = start.elapsed() > budget;
            let verdict = if let Some(why) = nodes.iter().find_map(|n| unfit(n)) {
                why
            } else if spent {
                Verdict::Unknown {
                    node: nodes[0].node.clone(),
                    why: format!("the {} s for checking were up", budget.as_secs()),
                }
            } else {
                if copy.is_none() {
                    let made = Copy::of(root)?;
                    let driver = open(made.root());
                    copy = Some((made, driver));
                }
                let (copy, driver) = copy.as_ref().expect("just made");
                verdict(
                    copy, driver, &nodes, &mut sound, &file.path, &source, &function,
                )?
            };
            out.push(Checked {
                path: file.path.clone(),
                name: function.name,
                line: function.line,
                returns: function.returns,
                verdict,
            });
        }
    }
    Ok(out)
}

/// Why `node`'s tests cannot say whether a function matters.
fn unfit(node: &Reached) -> Option<Verdict> {
    let why = if node.members.iter().any(|m| m.starts_with("cargo:")) {
        "it is tested from Rust, which is not checked this way yet"
    } else if !node.passed {
        "its tests have not passed on this code"
    } else {
        return None;
    };
    Some(Verdict::Unknown {
        node: node.node.clone(),
        why: why.to_owned(),
    })
}

fn verdict<'a>(
    copy: &Copy,
    driver: &Driver,
    nodes: &[&'a Reached],
    sound: &mut BTreeMap<&'a str, Result<(), String>>,
    path: &str,
    source: &str,
    function: &Function,
) -> ToolResult<Verdict> {
    // A test that fails in the copy anyway would seem to notice everything.
    for node in nodes {
        let works = sound
            .entry(&node.node)
            .or_insert_with(|| match run(driver, node) {
                Ran::Passed { .. } => Ok(()),
                Ran::Failed => Err("its tests fail in a copy of the repository".into()),
                Ran::Broken(why) => Err(format!("in a copy of the repository, {why}")),
            });
        if let Err(why) = works {
            return Ok(Verdict::Unknown {
                node: node.node.clone(),
                why: why.clone(),
            });
        }
    }
    copy.write(path, &function.corrupted)?;
    let mut all = (Vec::new(), 0);
    let mut verdict = None;
    for node in nodes {
        match run(driver, node) {
            Ran::Passed { passed, skipped } => {
                all.0.extend(passed);
                all.1 += skipped;
            }
            Ran::Failed => {
                verdict = Some(Verdict::Noticed);
                break;
            }
            Ran::Broken(why) => {
                verdict = Some(Verdict::Unknown {
                    node: node.node.clone(),
                    why: format!("with it wrong, {why}"),
                });
                break;
            }
        }
    }
    copy.write(path, source)?;
    Ok(verdict.unwrap_or_else(|| Verdict::Unnoticed {
        node: nodes[0].node.clone(),
        passed: all.0,
        skipped: all.1,
    }))
}

/// Runs `node`'s tests in the copy, whatever they did before.
fn run(driver: &Driver, node: &Reached) -> Ran {
    let params = TestRunParams {
        selection: Selection::All,
        filter: Some(node.members[0].clone()),
        max_bytes: None,
    };
    let items = match driver.test(&params) {
        Ok(report) => report.items,
        Err(e) => return Ran::Broken(format!("its tests did not run: {e}")),
    };
    let unbuilt = |i: &&RunItem| {
        i.outcome == ItemOutcome::Fail
            && i.reason
                .as_deref()
                .is_some_and(|r| r.starts_with("build failed"))
    };
    if items.iter().any(|i| i.outcome == ItemOutcome::ToolError) {
        return Ran::Broken("its tests did not run".into());
    }
    if items.iter().any(|i| unbuilt(&i)) {
        return Ran::Broken("it does not build".into());
    }
    if items.iter().any(|i| i.outcome == ItemOutcome::Fail) {
        return Ran::Failed;
    }
    let of = |outcome| items.iter().filter(move |i| i.outcome == outcome);
    let passed: Vec<String> = of(ItemOutcome::Pass).map(|i| i.name.clone()).collect();
    if passed.is_empty() {
        return Ran::Broken("none of its tests ran".into());
    }
    Ran::Passed {
        passed,
        skipped: of(ItemOutcome::Skipped).count(),
    }
}
