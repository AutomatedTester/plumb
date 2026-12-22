//! Changed code no test would notice breaking.
//!
//! Each changed function is corrupted on its own, in a copy of the
//! repository: what it returns comes out wrong, or, when it returns nothing,
//! it does nothing. Then the tests the change reaches run there, cheapest
//! first, until one fails. If none does, no test checks what the function
//! does.
//!
//! Only functions are corrupted, in Python, JavaScript and TypeScript: not
//! code outside functions, and not constructors, which come out as unknown.
//! Rust is not corrupted yet, and a caller can say so with [`is_rust`].
//!
//! The copy is what makes this safe, and what can make it wrong: a test
//! that reads the original, or an old build, never sees the corruption, and
//! seems not to notice it. So what the tests read is built again after each
//! change, and the copy leads nowhere back (see [`copy`]).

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
    protocol::{ItemOutcome, RunItem},
    tool::{ToolError, ToolResult},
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
    let words: Vec<&str> = stem.split(['_', '-']).collect();
    dirs.split('/')
        .any(|d| matches!(d, "test" | "tests" | "__tests__"))
        || matches!(words.first(), Some(&"test" | &"tests" | &"conftest"))
        || words.last() == Some(&"test")
        || [".test.", ".spec.", ".e2e."]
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
    /// They were stopped at their limit.
    Stopped,
    /// They could not tell.
    Broken(String),
}

const TIME_UP: &str = "the time for checking was up";

/// Corrupts each function `changed` touches and says whether the tests of
/// the nodes it reaches notice. `open` makes the driver for the copy.
/// Functions not reached before `budget` is spent are unknown.
pub fn check(
    root: &Path,
    changed: &[Changed],
    reached: &[Reached],
    budget: Duration,
    open: &dyn Fn(&Path) -> Driver,
) -> Vec<Checked> {
    let mut out = Vec::new();
    // Made when first needed.
    let mut bench: Option<Result<Bench, String>> = None;
    let until = Instant::now() + budget;
    for file in changed {
        let Some(language) = Language::of(&file.path).filter(|_| !is_test(&file.path)) else {
            continue;
        };
        // Cheapest first, as `reached` is.
        let nodes: Vec<&Reached> = reached
            .iter()
            .filter(|n| n.changes.contains(&file.path))
            .collect();
        // With none, no test reaches it.
        let Some(first) = nodes.first() else {
            continue;
        };
        let mut say = |name: &str, line: usize, returns: bool, verdict: Verdict| {
            out.push(Checked {
                path: file.path.clone(),
                name: name.to_owned(),
                line,
                returns,
                verdict,
            });
        };
        let unknown = |why: &str| Verdict::Unknown {
            node: first.node.clone(),
            why: why.to_owned(),
        };
        let source = match std::fs::read_to_string(root.join(&file.path)) {
            Ok(source) => source,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => {
                say(
                    "the file",
                    1,
                    true,
                    unknown(&format!("a file cannot be read: {e}")),
                );
                continue;
            }
        };
        let Some(found) = corrupt::functions(language, &source, &file.lines) else {
            say("the file", 1, true, unknown("a file does not parse"));
            continue;
        };
        for function in found.functions {
            let unfit = nodes.iter().find_map(|n| unfit(n));
            let verdict = unfit.unwrap_or_else(|| {
                if Instant::now() >= until {
                    return unknown(TIME_UP);
                }
                let bench = bench.get_or_insert_with(|| {
                    leads_back(root)?;
                    let copy = Copy::of(root).map_err(|e| e.to_string())?;
                    Ok(Bench {
                        driver: open(copy.root()),
                        copy,
                        until,
                        sound: BTreeMap::new(),
                        stale: None,
                    })
                });
                match bench {
                    Ok(bench) => bench
                        .verdict(&nodes, &file.path, &source, &function)
                        .unwrap_or_else(|e| unknown(&bench.copy.unplaced(&e.to_string()))),
                    Err(why) => unknown(&format!("the repository cannot be copied: {why}")),
                }
            });
            say(&function.name, function.line, function.returns, verdict);
        }
        if let Some(line) = found.outside {
            let why = "only functions are checked this way, and not constructors";
            say("the other code that changed", line, true, unknown(why));
        }
    }
    out
}

/// An error when the environment sends imports to the original at `root`,
/// so that tests in the copy would never see it corrupted.
fn leads_back(root: &Path) -> Result<(), String> {
    let root = root.canonicalize().map_err(|e| e.to_string())?;
    for name in ["PYTHONPATH", "NODE_PATH"] {
        let paths = std::env::var_os(name).unwrap_or_default();
        // A relative one is read from where a test runs, in the copy.
        let into = |p: std::path::PathBuf| {
            p.is_absolute() && p.canonicalize().is_ok_and(|p| p.starts_with(&root))
        };
        if std::env::split_paths(&paths).any(into) {
            return Err(format!("{name} would lead its tests to the original"));
        }
    }
    Ok(())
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

/// The copy, and what is known of the tests in it.
struct Bench {
    copy: Copy,
    driver: Driver,
    until: Instant,
    /// How long each node's tests took on the code as it is, or why they
    /// cannot be used.
    sound: BTreeMap<String, Result<Duration, String>>,
    /// The file last corrupted. It is as it was again, but what was built
    /// from it is not.
    stale: Option<String>,
}

impl Bench {
    fn verdict(
        &mut self,
        nodes: &[&Reached],
        path: &str,
        source: &str,
        function: &Function,
    ) -> ToolResult<Verdict> {
        let another = |stale: &String| stale != path;
        let again = "the code as it is does not build again in a copy of the repository";
        if self.stale.as_ref().is_some_and(another) && !self.rebuild()? {
            return Ok(Verdict::Unknown {
                node: nodes[0].node.clone(),
                why: again.into(),
            });
        }
        // A test that fails in the copy anyway would seem to notice
        // everything.
        for node in nodes {
            if !self.sound.contains_key(&node.node) {
                // Built from the last corruption of this same file.
                if !self.rebuild()? {
                    return Ok(Verdict::Unknown {
                        node: node.node.clone(),
                        why: again.into(),
                    });
                }
                let start = Instant::now();
                let works = match self.run(node, self.left()) {
                    Ran::Passed { .. } => Ok(start.elapsed()),
                    Ran::Failed => Err("its tests fail in a copy of the repository".into()),
                    Ran::Stopped => Err(TIME_UP.into()),
                    Ran::Broken(why) => Err(format!("in a copy of the repository, {why}")),
                };
                self.sound.insert(node.node.clone(), works);
            }
            if let Err(why) = &self.sound[&node.node] {
                return Ok(Verdict::Unknown {
                    node: node.node.clone(),
                    why: why.clone(),
                });
            }
        }
        self.stale = Some(path.to_owned());
        self.copy.write(path, &function.corrupted)?;
        let verdict = self.noticed(nodes, path);
        self.copy.write(path, source)?;
        verdict
    }

    /// What `nodes` make of the copy with `path` corrupted.
    fn noticed(&self, nodes: &[&Reached], path: &str) -> ToolResult<Verdict> {
        let unknown = |node: &Reached, why: String| Verdict::Unknown {
            node: node.node.clone(),
            why,
        };
        if !self.build(path)? {
            return Ok(unknown(nodes[0], "with it wrong, it does not build".into()));
        }
        let mut all = (Vec::new(), 0);
        for node in nodes {
            // Wrong code can wait for ever; a test that does has noticed.
            let took = self.sound[&node.node].clone().unwrap_or_default();
            let limit = took * 3 + Duration::from_secs(10);
            let left = self.left();
            match self.run(node, limit.min(left)) {
                Ran::Passed { passed, skipped } => {
                    all.0.extend(passed);
                    all.1 += skipped;
                }
                Ran::Failed => return Ok(Verdict::Noticed),
                Ran::Stopped if limit < left => return Ok(Verdict::Noticed),
                Ran::Stopped => return Ok(unknown(node, TIME_UP.into())),
                Ran::Broken(why) => return Ok(unknown(node, format!("with it wrong, {why}"))),
            }
        }
        Ok(Verdict::Unnoticed {
            node: nodes[0].node.clone(),
            passed: all.0,
            skipped: all.1,
        })
    }

    /// Builds again what was built from corrupted code: whether it built.
    fn rebuild(&mut self) -> ToolResult<bool> {
        if let Some(stale) = &self.stale {
            if !self.build(stale)? {
                return Ok(false);
            }
        }
        self.stale = None;
        Ok(true)
    }

    /// Builds what the tests a change to `path` reaches read from other
    /// targets: whether it all built.
    fn build(&self, path: &str) -> ToolResult<bool> {
        for target in self.driver.built_between(&[path.into()])? {
            if !self.driver.build_alone(&target, self.left())? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn left(&self) -> Duration {
        self.until.saturating_duration_since(Instant::now())
    }

    /// Runs `node`'s tests in the copy.
    fn run(&self, node: &Reached, limit: Duration) -> Ran {
        let broken = |e: ToolError| {
            let why = self.copy.unplaced(&e.to_string());
            Ran::Broken(format!("its tests did not run ({why})"))
        };
        let ran = match self.driver.test_alone(&node.node, limit) {
            Ok(ran) => ran,
            Err(e) => return broken(e),
        };
        let unbuilt = |i: &RunItem| {
            i.outcome == ItemOutcome::Fail
                && i.reason
                    .as_deref()
                    .is_some_and(|r| r.starts_with("build failed"))
        };
        let items = match ran.items {
            // A build that ran out of time says nothing of the tests.
            Ok(items) if ran.stopped && items.iter().any(unbuilt) => {
                return Ran::Broken("building it took too long".into())
            }
            _ if ran.stopped => return Ran::Stopped,
            Ok(items) => items,
            Err(e) => return broken(e),
        };
        if items.iter().any(|i| i.outcome == ItemOutcome::ToolError) {
            return Ran::Broken("its tests did not run".into());
        }
        if items.iter().any(unbuilt) {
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
}
