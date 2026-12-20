//! The wired engine: what the daemon's methods do, joined to the crates that
//! do the work. Integration (W8) grows it one method at a time; every method
//! it does not override still answers `not_implemented`.

use std::path::{Path, PathBuf};

use plumb_build::driver::Driver;
use plumb_daemon::engine::Engine;
use plumb_protocol::{timeline::Run, tool::ToolResult};
use plumb_timeline::Store;

/// The engine `plumb up` and the built-in daemon run.
pub struct Wired {
    #[allow(dead_code)]
    driver: Driver,
    store: Store,
}

impl Wired {
    /// An engine for the repository at `root`.
    pub fn for_repo(root: impl Into<PathBuf>) -> ToolResult<Wired> {
        let root = root.into();
        let timelines = root.join("target").join("plumb").join("timelines");
        Wired::new(Driver::for_repo(root), timelines)
    }

    pub fn new(driver: Driver, timelines: impl Into<PathBuf>) -> ToolResult<Wired> {
        Ok(Wired {
            driver,
            store: Store::open(timelines.into())?,
        })
    }

    /// Where timelines are kept.
    pub fn timelines(&self) -> &Path {
        self.store.root()
    }

    /// A run's record, such as its outcome.
    pub fn run_info(&self, run: &str) -> ToolResult<Run> {
        self.store.run_info(run)
    }
}

impl Engine for Wired {}
