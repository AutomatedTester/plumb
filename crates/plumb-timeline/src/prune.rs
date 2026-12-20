//! Pruning: keep what first divergence needs, drop the rest.
//!
//! The accepted baseline of a run is the last passing run of its test at the
//! nearest ancestor commit, so at any one commit only the last pass of a
//! test can ever be chosen. An earlier pass of the same test at the same
//! commit is never a baseline again; once it is older than the window, it
//! goes, and so does every blob that no remaining run names.

use std::{
    collections::{HashMap, HashSet},
    fs,
    time::SystemTime,
};

use plumb_protocol::{
    timeline::{Run, RunOutcome},
    tool::ToolResult,
};
use serde_json::Value;

use crate::{store::internal, Store};

/// What [`Store::prune`] removed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Pruned {
    /// Runs removed, by id.
    pub runs: Vec<String>,
    /// How many blobs were removed.
    pub blobs: usize,
}

/// When a file was last written, or `None` when that cannot be read.
fn modified(path: &std::path::Path) -> Option<SystemTime> {
    fs::metadata(path).and_then(|m| m.modified()).ok()
}

/// Collects every `sha256:<hex>` string anywhere in `v`.
fn hashes(v: &Value, out: &mut HashSet<String>) {
    match v {
        Value::String(s) => {
            if let Some(hex) = s.strip_prefix("sha256:") {
                out.insert(hex.to_string());
            }
        }
        Value::Array(items) => items.iter().for_each(|i| hashes(i, out)),
        Value::Object(map) => map.values().for_each(|i| hashes(i, out)),
        _ => {}
    }
}

impl Store {
    /// Removes passing runs that can never be an accepted baseline again,
    /// and blobs no remaining run names, when they were last written before
    /// `cutoff`. A run still being written, a failure, a tool error and a
    /// run without a test or commit are always kept.
    pub fn prune(&self, cutoff: SystemTime) -> ToolResult<Pruned> {
        let mut pruned = Pruned::default();
        let runs = self.runs()?;
        let run_dir = |id: &str| self.root().join("runs").join(id);

        // The last pass of each test at each commit, by start time and then
        // by when its record was last written.
        let order = |r: &Run| (r.started_at.clone(), modified(&run_dir(&r.id).join(RUN)));
        let mut last: HashMap<(&str, &str), &Run> = HashMap::new();
        for run in &runs {
            if let (RunOutcome::Pass, Some(test), Some(commit)) =
                (run.outcome, &run.test, &run.commit)
            {
                let slot = last.entry((test, commit)).or_insert(run);
                if order(run) > order(slot) {
                    *slot = run;
                }
            }
        }
        for run in &runs {
            let (Some(test), Some(commit)) = (&run.test, &run.commit) else {
                continue;
            };
            let superseded = run.outcome == RunOutcome::Pass
                && last
                    .get(&(test.as_str(), commit.as_str()))
                    .is_some_and(|l| l.id != run.id);
            let old = modified(&run_dir(&run.id).join(RUN)).is_some_and(|t| t < cutoff);
            if superseded && old {
                fs::remove_dir_all(run_dir(&run.id)).map_err(internal("remove run"))?;
                pruned.runs.push(run.id.clone());
            }
        }

        // Every blob a remaining run names, in any field of any event.
        let mut named = HashSet::new();
        for entry in fs::read_dir(self.root().join("runs")).map_err(internal("list runs"))? {
            let entry = entry.map_err(internal("list runs"))?;
            let Some(id) = entry.file_name().to_str().map(str::to_string) else {
                continue;
            };
            if let Ok(events) = self.read_log(&id) {
                for event in events {
                    hashes(&event.body, &mut named);
                }
            } else if entry.path().is_dir() {
                // A log we cannot read may name any blob: keep them all.
                return Ok(pruned);
            }
        }
        let dir = self.blobs().root().join("sha256");
        for entry in fs::read_dir(&dir).map_err(internal("list blobs"))? {
            let entry = entry.map_err(internal("list blobs"))?;
            let name = entry.file_name();
            let Some(hex) = name.to_str() else { continue };
            let old = modified(&entry.path()).is_some_and(|t| t < cutoff);
            if old && !named.contains(hex) {
                fs::remove_file(entry.path()).map_err(internal("remove blob"))?;
                pruned.blobs += 1;
            }
        }
        Ok(pruned)
    }
}

const RUN: &str = "run.json";
