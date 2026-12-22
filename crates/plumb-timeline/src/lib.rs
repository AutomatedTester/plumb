//! The timeline: one append-only log per run, ordered by the run clock, with
//! large bodies stored once in a content-addressed blob store.
//!
//! [`Store`] is the implementation: a directory holding one append-only log
//! per run and a blob store shared by every run. [`Unimplemented`] remains
//! for callers that want a stub which answers every call with a tool error.

use plumb_protocol::{
    protocol::HistoryPredicate,
    timeline::{Event, Origin, RunOutcome, Stream},
    tool::{ToolError, ToolResult},
};
use serde_json::Value;

mod blob;
pub mod history;
mod prune;
mod store;
pub mod tree;

pub use blob::BlobStore;
pub use prune::BlobGc;
pub use store::{Clock, RunOptions, RunWriter, Store, WallClock};
pub use tree::{Tree, TreeChanges};

/// A content hash, written `sha256:<64 hex digits>`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Hash(pub String);

/// Which events to read back. Every bound is inclusive and every filter
/// that is `None` matches everything.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Query {
    pub streams: Option<Vec<Stream>>,
    pub from_seq: Option<u64>,
    pub to_seq: Option<u64>,
    /// Run-clock time bounds, in nanoseconds since the run started.
    pub from_t: Option<u64>,
    pub to_t: Option<u64>,
    /// Stop once the serialized events would pass this many bytes. The
    /// first matching event is always returned, however large.
    pub max_bytes: Option<u64>,
}

/// Writes one run. Sequence numbers start at 0 and have no gaps.
pub trait TimelineWriter: Send + Sync {
    /// The run this writer appends to.
    fn run(&self) -> &str;
    /// Appends an event with no origin and returns its sequence number.
    fn append(&self, stream: Stream, cause: Option<&str>, body: Value) -> ToolResult<u64> {
        self.append_from(stream, cause, None, body)
    }
    /// Appends an event that happened in `origin` (the process, and the
    /// trace it belongs to) and returns its sequence number.
    fn append_from(
        &self,
        stream: Stream,
        cause: Option<&str>,
        origin: Option<&Origin>,
        body: Value,
    ) -> ToolResult<u64>;
    /// Stores bytes once, however many runs refer to them.
    fn put_blob(&self, bytes: &[u8]) -> ToolResult<Hash>;
    /// Declares a source of nondeterminism, such as `wall-clock`.
    fn declare_nondeterminism(&self, what: &str) -> ToolResult<()>;
    /// Closes the run with its outcome.
    fn finish(&self, outcome: RunOutcome) -> ToolResult<()>;
}

/// Reads runs back, for queries, history assertions and the live view.
pub trait TimelineReader: Send + Sync {
    fn events(&self, run: &str, query: &Query) -> ToolResult<Vec<Event>>;
    fn blob(&self, hash: &Hash) -> ToolResult<Vec<u8>>;
    /// Evaluates a history predicate. Returns the matching sequence numbers
    /// and whether the predicate held.
    fn history(
        &self,
        run: &str,
        predicate: HistoryPredicate,
        subject: &dyn Fn(&Event) -> bool,
        other: Option<&dyn Fn(&Event) -> bool>,
    ) -> ToolResult<(bool, Vec<u64>)>;
}

/// The stub for callers with no timeline store.
#[derive(Debug, Default)]
pub struct Unimplemented;

const NI: ToolError = ToolError::NotImplemented("timeline");

impl TimelineWriter for Unimplemented {
    fn run(&self) -> &str {
        ""
    }
    fn append_from(
        &self,
        _: Stream,
        _: Option<&str>,
        _: Option<&Origin>,
        _: Value,
    ) -> ToolResult<u64> {
        Err(NI)
    }
    fn put_blob(&self, _: &[u8]) -> ToolResult<Hash> {
        Err(NI)
    }
    fn declare_nondeterminism(&self, _: &str) -> ToolResult<()> {
        Err(NI)
    }
    fn finish(&self, _: RunOutcome) -> ToolResult<()> {
        Err(NI)
    }
}

impl TimelineReader for Unimplemented {
    fn events(&self, _: &str, _: &Query) -> ToolResult<Vec<Event>> {
        Err(NI)
    }
    fn blob(&self, _: &Hash) -> ToolResult<Vec<u8>> {
        Err(NI)
    }
    fn history(
        &self,
        _: &str,
        _: HistoryPredicate,
        _: &dyn Fn(&Event) -> bool,
        _: Option<&dyn Fn(&Event) -> bool>,
    ) -> ToolResult<(bool, Vec<u64>)> {
        Err(NI)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_stub_reports_a_tool_error_not_a_verdict() {
        let w: &dyn TimelineWriter = &Unimplemented;
        assert_eq!(w.append(Stream::Action, None, Value::Null), Err(NI));
        let r: &dyn TimelineReader = &Unimplemented;
        assert_eq!(r.events("r1", &Query::default()), Err(NI));
    }
}
