//! Pruning, the store's half: removing runs by id, safely, and collecting
//! blobs that no run names. Which runs may go is decided by whoever knows
//! what they are still needed for (plumb-diverge's `baseline::superseded`).

use std::{collections::HashSet, fs, io, path::Path, time::SystemTime};

use plumb_protocol::{timeline::RunOutcome, tool::ToolResult};
use serde_json::Value;

use crate::{
    store::{check_run_id, internal},
    Store,
};

/// What [`Store::collect_blobs`] did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BlobGc {
    /// How many blobs were removed.
    pub removed: usize,
    /// Set when every blob was kept because some run could not be read,
    /// saying which.
    pub kept_all_because: Option<String>,
}

/// When a file was last written, or `None` when that cannot be read.
fn modified(path: &Path) -> Option<SystemTime> {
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
    fn trash(&self) -> std::path::PathBuf {
        self.root().join("trash")
    }

    /// Removes the runs named in `ids` that are finished and whose record
    /// was last written before `cutoff`, and returns the ids removed. A run
    /// that is missing, still going or newer is left alone. Each run is
    /// first moved out of `runs/` in one step, so readers see it whole or
    /// not at all.
    pub fn remove_runs(&self, ids: &[&str], cutoff: SystemTime) -> ToolResult<Vec<String>> {
        let trash = self.trash();
        // What an earlier prune could not finish deleting.
        let _ = fs::remove_dir_all(&trash);
        fs::create_dir_all(&trash).map_err(internal("create trash"))?;
        let mut removed = vec![];
        for (n, id) in ids.iter().enumerate() {
            if check_run_id(id).is_err() {
                continue;
            }
            let Ok(run) = self.run_info(id) else { continue };
            let dir = self.root().join("runs").join(id);
            let old = modified(&dir.join("run.json")).is_some_and(|t| t < cutoff);
            if run.outcome == RunOutcome::Running || !old {
                continue;
            }
            let gone = trash.join(format!("{n}-{id}"));
            match fs::rename(&dir, &gone) {
                Ok(()) => {
                    let _ = fs::remove_dir_all(&gone);
                    removed.push(id.to_string());
                }
                // Another prune took it first.
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => return Err(internal("remove run")(e)),
            }
        }
        let _ = fs::remove_dir_all(&trash);
        Ok(removed)
    }

    /// Removes every blob last written before `cutoff` that no event of any
    /// run names, in any field. If some run cannot be read, it may name any
    /// blob, so every blob is kept and [`BlobGc::kept_all_because`] says
    /// which run.
    pub fn collect_blobs(&self, cutoff: SystemTime) -> ToolResult<BlobGc> {
        let mut named = HashSet::new();
        for entry in fs::read_dir(self.root().join("runs")).map_err(internal("list runs"))? {
            let entry = entry.map_err(internal("list runs"))?;
            let Some(id) = entry.file_name().to_str().map(str::to_string) else {
                continue;
            };
            if check_run_id(&id).is_err() || !entry.path().is_dir() {
                continue;
            }
            match self.read_log(&id) {
                Ok(events) => events.iter().for_each(|e| hashes(&e.body, &mut named)),
                Err(e) => {
                    return Ok(BlobGc {
                        removed: 0,
                        kept_all_because: Some(format!("run {id} cannot be read: {e}")),
                    })
                }
            }
        }
        let mut gc = BlobGc::default();
        let dir = self.blobs().root().join("sha256");
        for entry in fs::read_dir(&dir).map_err(internal("list blobs"))? {
            let Ok(entry) = entry else { continue };
            let name = entry.file_name();
            let Some(hex) = name.to_str() else { continue };
            let old = modified(&entry.path()).is_some_and(|t| t < cutoff);
            if old && !named.contains(hex) && fs::remove_file(entry.path()).is_ok() {
                gc.removed += 1;
            }
        }
        Ok(gc)
    }
}
