//! What `session.fork` needs of a finished run (the daemon's
//! [`KeptRun`]), kept beside the run in the timeline store, at
//! `<store>/forks/<run>.json`, so a daemon that did not run it can fork
//! it: a test script's own daemon and an agent's share one store.

use std::path::PathBuf;

use plumb_daemon::engine::{EngineResult, KeptRun};
use plumb_protocol::tool::ToolError;
use plumb_timeline::Store;

fn path(store: &Store, run: &str) -> EngineResult<PathBuf> {
    let ok = !run.is_empty()
        && !run.starts_with('.')
        && run
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'));
    if !ok {
        return Err(ToolError::Internal(format!("run id {run:?} is not a run id")).into());
    }
    Ok(store.root().join("forks").join(format!("{run}.json")))
}

pub(crate) fn keep(store: &Store, run: &str, kept: &KeptRun) -> EngineResult<()> {
    let path = path(store, run)?;
    let internal = |e: std::io::Error| -> plumb_protocol::protocol::Error {
        ToolError::Internal(format!("cannot keep {}: {e}", path.display())).into()
    };
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(internal)?;
    }
    let json = serde_json::to_vec(kept)
        .map_err(|e| ToolError::Internal(format!("cannot write what run {run} kept: {e}")))?;
    // Whole or not at all: a reader never sees half a file.
    let partial = path.with_extension("json.partial");
    std::fs::write(&partial, json).map_err(internal)?;
    std::fs::rename(&partial, &path).map_err(internal)
}

pub(crate) fn kept(store: &Store, run: &str) -> EngineResult<Option<KeptRun>> {
    let path = path(store, run)?;
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => {
            return Err(ToolError::Internal(format!("cannot read {}: {e}", path.display())).into())
        }
    };
    serde_json::from_slice(&bytes).map(Some).map_err(|e| {
        ToolError::Internal(format!("{} is not what a run kept: {e}", path.display())).into()
    })
}

/// Forgets what the `runs` removed from the store kept.
pub(crate) fn forget(store: &Store, runs: &[String]) {
    for run in runs {
        if let Ok(path) = path(store, run) {
            let _ = std::fs::remove_file(path);
        }
    }
}
