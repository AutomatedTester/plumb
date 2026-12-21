//! What a change reaches: the test nodes whose inputs, or whose
//! dependencies' inputs, differ from a base commit's, cheapest first.
//!
//! The caller says what differs ([`Edits`]): which files, and what
//! `plumb.toml` was at the base. The graph says the rest. The base's own
//! graph is never built, so nothing is checked out or compiled to answer.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use plumb_protocol::{protocol::ItemOutcome, tool::ToolResult};

use crate::components;
use crate::driver::{Config, Driver};
use crate::graph::Graph;
use crate::{world, Target};

/// How the working tree differs from a base commit.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Edits {
    /// Files added, changed or removed since the base, relative to the
    /// repository root.
    pub files: Vec<PathBuf>,
    /// `plumb.toml` as the base had it; `None` when it had none. Read only
    /// when `files` names `plumb.toml`.
    pub config: Option<String>,
}

/// A node with tests that a change reaches.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reached {
    /// The graph node's id.
    pub node: String,
    /// The targets it stands for.
    pub members: Vec<String>,
    /// Its hash in the working tree.
    pub hash: String,
    /// What changed below it, sorted: files relative to the root, and
    /// tables of `plumb.toml`.
    pub changes: Vec<String>,
    /// Its tests, as its last run named them; `None` when it has not been
    /// run here, so whether it has any is not known.
    pub tests: Option<Vec<String>>,
    /// How long those tests took, where the adapter could tell.
    pub took: Option<Duration>,
    /// Whether every one of them passed on the working tree as it is.
    pub passed: bool,
}

impl Driver {
    /// The nodes with tests that `edits` reaches, cheapest first: by how
    /// long their last run took, then those of unknown cost, the ones that
    /// need no world before the ones that do.
    pub fn reached(&self, edits: &Edits) -> ToolResult<Vec<Reached>> {
        let (targets, owner) = self.targets()?;
        let graph = Graph::new(self.root(), &targets)?;
        let mut changed = changed_by_files(self.root(), &targets, &edits.files);
        if edits.files.iter().any(|f| f == Path::new("plumb.toml")) {
            let now = self.config()?;
            for (target, table) in changed_by_config(self.root(), &targets, &now, edits, &owner) {
                changed.entry(target).or_default().insert(table);
            }
        }

        let results = self.load();
        // Every node's changes are its own and its dependencies'; nodes
        // come after their dependencies, so one pass gathers them.
        let mut below: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
        let mut in_world: BTreeSet<&str> = BTreeSet::new();
        let mut out: Vec<(bool, Reached)> = Vec::new();
        for node in graph.nodes() {
            let mut changes: BTreeSet<&str> = node
                .members
                .iter()
                .filter_map(|m| changed.get(m))
                .flatten()
                .map(String::as_str)
                .collect();
            for dep in &node.deps {
                if let Some(theirs) = below.get(dep.as_str()) {
                    changes.extend(theirs);
                }
            }
            if node.deps.iter().any(|d| d == world::TABLE) {
                in_world.insert(&node.id);
            }
            if changes.is_empty() {
                continue;
            }
            let last = results.nodes.get(&node.id);
            let has_tests = node.members.iter().any(|m| owner.contains_key(m))
                && last.map_or(true, |r| !r.items.is_empty());
            if has_tests {
                out.push((
                    in_world.contains(node.id.as_str()),
                    Reached {
                        node: node.id.clone(),
                        members: node.members.clone(),
                        hash: node.hash.clone(),
                        changes: changes.iter().map(|c| c.to_string()).collect(),
                        tests: last.map(|r| r.items.iter().map(|i| i.name.clone()).collect()),
                        took: last.and_then(|r| r.millis).map(Duration::from_millis),
                        passed: last.is_some_and(|r| {
                            r.hash == node.hash
                                && r.items.iter().any(|i| i.outcome == ItemOutcome::Pass)
                                && r.passed()
                        }),
                    },
                ));
            }
            below.insert(&node.id, changes);
        }
        out.sort_by_key(|(world, r)| match r.took {
            Some(took) => (false, took, false, r.node.clone()),
            None => (true, Duration::ZERO, *world, r.node.clone()),
        });
        Ok(out.into_iter().map(|(_, r)| r).collect())
    }
}

/// The targets each changed file feeds, with the files. A removed file
/// feeds no target now, so it counts against every target that still has
/// inputs in the nearest directory above it; that can name a target too
/// many, never one too few, unless its whole target went with it.
fn changed_by_files(
    root: &Path,
    targets: &[Target],
    files: &[PathBuf],
) -> BTreeMap<String, BTreeSet<String>> {
    let root = world::normalize(root);
    let inputs: Vec<(&Target, BTreeSet<PathBuf>)> = targets
        .iter()
        .map(|t| (t, t.inputs.iter().map(|p| world::normalize(p)).collect()))
        .collect();
    let mut out: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for file in files {
        let path = world::normalize(&root.join(file));
        let mut fed: Vec<&Target> = having(&inputs, |i| i.contains(&path));
        if fed.is_empty() && !path.exists() {
            let mut dir = path.parent();
            while let Some(d) = dir.filter(|d| d.starts_with(&root) && *d != root) {
                fed = having(&inputs, |i| i.iter().any(|p| p.starts_with(d)));
                if !fed.is_empty() {
                    break;
                }
                dir = d.parent();
            }
        }
        for t in fed {
            out.entry(t.id.clone())
                .or_default()
                .insert(file.to_string_lossy().replace('\\', "/"));
        }
    }
    out
}

fn having<'a>(
    inputs: &[(&'a Target, BTreeSet<PathBuf>)],
    fits: impl Fn(&BTreeSet<PathBuf>) -> bool,
) -> Vec<&'a Target> {
    inputs
        .iter()
        .filter(|(_, i)| fits(i))
        .map(|(t, _)| *t)
        .collect()
}

/// The targets whose part of `plumb.toml` differs from the base's, with
/// the table that does. A base file that does not read as today's Plumb
/// reads it counts as one with nothing in it.
fn changed_by_config(
    root: &Path,
    targets: &[Target],
    now: &Config,
    edits: &Edits,
    owner: &BTreeMap<String, usize>,
) -> Vec<(String, String)> {
    let text = edits.config.as_deref().unwrap_or_default();
    let then: Config = toml::from_str(text).unwrap_or_default();
    let mut out = Vec::new();
    for t in targets {
        if now.build.targets.get(&t.id) != then.build.targets.get(&t.id) {
            let table = format!("plumb.toml [build.targets.{:?}]", t.id);
            out.push((t.id.clone(), table));
        }
    }

    let known = owner.keys().cloned().collect();
    let base = world::targets(root, &then.world.unwrap_or_default(), &known).unwrap_or_default();
    for t in targets.iter().filter(|t| world::is_world(&t.id)) {
        if !base.contains(t) {
            out.push((t.id.clone(), "plumb.toml [world]".into()));
        }
    }

    let components = |text: &str| -> toml::Table {
        toml::from_str::<toml::Table>(text)
            .ok()
            .and_then(|mut t| t.remove("components"))
            .and_then(|c| c.try_into().ok())
            .unwrap_or_default()
    };
    let current = std::fs::read_to_string(root.join("plumb.toml")).unwrap_or_default();
    let (now, then) = (components(&current), components(text));
    for (name, decl) in &now {
        if then.get(name) != Some(decl) {
            out.push((
                format!("{}{name}", components::PREFIX),
                format!("plumb.toml [components.{name}]"),
            ));
        }
    }
    out
}
