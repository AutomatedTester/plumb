//! The on-disk timeline store.

use std::path::PathBuf;

use plumb_protocol::{
    protocol::{HistoryPredicate, TimelineQueryResult},
    timeline::{Event, Run, RunOutcome, Stream},
    tool::{ToolError, ToolResult},
};
use serde_json::Value;

use crate::{BlobStore, Hash, Query, TimelineReader, TimelineWriter};

const NI: ToolError = ToolError::NotImplemented("timeline store");

/// The run clock: nanoseconds since the run started.
pub trait Clock: Send + Sync {
    fn now(&self) -> u64;
}

/// The phase 1 run clock. Runs that use it declare `wall-clock`.
#[derive(Debug)]
pub struct WallClock(std::time::Instant);

impl Default for WallClock {
    fn default() -> Self {
        Self(std::time::Instant::now())
    }
}

impl Clock for WallClock {
    fn now(&self) -> u64 {
        u64::try_from(self.0.elapsed().as_nanos()).unwrap_or(u64::MAX)
    }
}

/// How to start a run.
#[derive(Default)]
pub struct RunOptions {
    /// RFC 3339 timestamp of when the run started.
    pub started_at: String,
    /// The dependency hash the run ran under (from the build graph).
    pub dep_hash: Option<Hash>,
    /// The run clock. `None` means [`WallClock`], which declares
    /// `wall-clock` nondeterminism.
    pub clock: Option<Box<dyn Clock>>,
}

/// A directory of runs plus the blob store they share:
/// `<root>/runs/<id>/{run.json,events.jsonl}` and `<root>/blobs/`.
#[derive(Debug, Clone)]
pub struct Store {
    root: PathBuf,
    blobs: BlobStore,
}

impl Store {
    /// Opens a store, creating the directory if it is missing.
    pub fn open(root: impl Into<PathBuf>) -> ToolResult<Self> {
        let root = root.into();
        let blobs = BlobStore::open(root.join("blobs"))?;
        Ok(Self { root, blobs })
    }

    /// The directory this store lives in.
    pub fn root(&self) -> &std::path::Path {
        &self.root
    }

    pub fn blobs(&self) -> &BlobStore {
        &self.blobs
    }

    /// Starts a new run. Fails if a run with this id exists.
    pub fn create_run(&self, _id: &str, _options: RunOptions) -> ToolResult<RunWriter> {
        Err(NI)
    }

    /// The run's record: outcome, nondeterminism and dependency hash.
    pub fn run_info(&self, _id: &str) -> ToolResult<Run> {
        Err(NI)
    }

    /// Every run in the store, ordered by id.
    pub fn runs(&self) -> ToolResult<Vec<Run>> {
        Err(NI)
    }

    /// Reads events back with the byte accounting `timeline.query` replies
    /// with. `next_seq` is set when `max_bytes` cut the page short.
    pub fn query(&self, _run: &str, _query: &Query) -> ToolResult<TimelineQueryResult> {
        Err(NI)
    }
}

/// Appends to one run.
pub struct RunWriter {
    run: String,
}

impl std::fmt::Debug for RunWriter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RunWriter").field("run", &self.run).finish()
    }
}

impl TimelineWriter for RunWriter {
    fn run(&self) -> &str {
        &self.run
    }
    fn append(&self, _stream: Stream, _cause: Option<&str>, _body: Value) -> ToolResult<u64> {
        Err(NI)
    }
    fn put_blob(&self, _bytes: &[u8]) -> ToolResult<Hash> {
        Err(NI)
    }
    fn declare_nondeterminism(&self, _what: &str) -> ToolResult<()> {
        Err(NI)
    }
    fn finish(&self, _outcome: RunOutcome) -> ToolResult<()> {
        Err(NI)
    }
}

impl TimelineReader for Store {
    fn events(&self, run: &str, query: &Query) -> ToolResult<Vec<Event>> {
        Ok(self.query(run, query)?.events)
    }
    fn blob(&self, hash: &Hash) -> ToolResult<Vec<u8>> {
        self.blobs.get(hash)
    }
    fn history(
        &self,
        _run: &str,
        _predicate: HistoryPredicate,
        _subject: &dyn Fn(&Event) -> bool,
        _other: Option<&dyn Fn(&Event) -> bool>,
    ) -> ToolResult<(bool, Vec<u64>)> {
        Err(ToolError::NotImplemented("timeline history"))
    }
}
