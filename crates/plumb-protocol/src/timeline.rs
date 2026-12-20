//! The timeline event format: one append-only log per run.

use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stream {
    Action,
    Tree,
    Network,
    Log,
    Clock,
    Frame,
}

/// One thing that happened during a run. Large bodies are stored once in
/// the blob store and referenced as `{"blob": "sha256:..."}`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Event {
    pub seq: u64,
    /// Nanoseconds since the run started, on the run clock.
    pub t: u64,
    pub stream: Stream,
    pub run: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cause: Option<String>,
    pub body: Value,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunOutcome {
    Pass,
    Fail,
    ToolError,
    Running,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Run {
    pub id: String,
    /// RFC 3339 timestamp of when the run started.
    pub started_at: String,
    pub outcome: RunOutcome,
    /// Every declared source of nondeterminism. Empty means fully controlled.
    pub nondeterminism: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dep_hash: Option<String>,
    /// The test this run checked, as `RunItem::name` gives it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub test: Option<String>,
    /// The git commit the run was built from, in full.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
}

/// Which step of a request a [`NetworkBody`] records.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NetworkPhase {
    /// The browser sent it.
    Request,
    /// It was answered.
    Response,
    /// It failed in the browser or on the network.
    Error,
    /// The world is gated and nothing declared answers it: the test fails
    /// with its name.
    Refused,
}

/// The body of an event on the network stream: one step of one request.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NetworkBody {
    pub phase: NetworkPhase,
    /// The request's id, the same on each of its steps.
    pub request: String,
    pub method: String,
    pub url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub redirect_count: Option<u64>,
    /// Required for [`NetworkPhase::Response`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mime_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_cache: Option<bool>,
    /// Required for [`NetworkPhase::Error`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// From the request step to this one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<f64>,
    /// What answered it, when the world is gated. Never on a refused request.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answered_by: Option<AnsweredBy>,
    /// True when the request matched a declared poll.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub periodic: Option<bool>,
    /// The blob hash of the request body.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_body: Option<String>,
    /// The blob hash of the response body.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub response_body: Option<String>,
}

/// What answered a request in a gated world.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum AnsweredBy {
    /// A fixture, by its name in `[world]`.
    Fixture { name: String },
    /// An entry of a tape: its path from the repository root and its index.
    Tape { tape: String, entry: u64 },
    /// A pass-through host, by the pattern that matched.
    PassThrough { host: String },
}

/// Whether the run clock is virtual or wall time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClockMode {
    Virtual,
    Real,
}

/// Why the virtual clock moved.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AdvanceReason {
    /// `clock.advance` by a duration.
    Duration,
    /// `clock.advance` to the next due timer.
    NextTimer,
}

/// The body of an event on the clock stream.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ClockBody {
    /// The run's first clock event.
    Start {
        mode: ClockMode,
        /// RFC 3339 wall time the clock starts at.
        wall: String,
        /// The random seed; absent when random numbers are not seeded.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        seed: Option<u32>,
    },
    /// The virtual clock moved. `from` and `to` are nanoseconds on the run
    /// clock, the space of [`Event::t`].
    Advance {
        from: u64,
        to: u64,
        reason: AdvanceReason,
        fired: u64,
    },
    /// A timer or time source the probe could not take over: it runs on
    /// real time and is declared as nondeterminism.
    Escaped {
        api: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        detail: Option<String>,
    },
}

/// Plumb's record, on the action stream, that a run's browser state was
/// restored from a snapshot before the app opened. `name` and `id` are the
/// snapshot's, `state` the blob holding its `SnapshotState`, `bytes` that
/// blob's size. Serialized with `source: "plumb"` and
/// `event: "snapshot.restored"`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SnapshotRestoredBody {
    pub source: PlumbSource,
    pub event: SnapshotRestoredEvent,
    pub name: String,
    pub id: String,
    pub state: String,
    pub bytes: u64,
}

/// The `source` of a record Plumb writes itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlumbSource {
    Plumb,
}

/// The `event` of a [`SnapshotRestoredBody`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SnapshotRestoredEvent {
    #[serde(rename = "snapshot.restored")]
    SnapshotRestored,
}

impl SnapshotRestoredBody {
    /// The record for a restored snapshot.
    pub fn new(
        name: impl Into<String>,
        id: impl Into<String>,
        state: impl Into<String>,
        bytes: u64,
    ) -> Self {
        Self {
            source: PlumbSource::Plumb,
            event: SnapshotRestoredEvent::SnapshotRestored,
            name: name.into(),
            id: id.into(),
            state: state.into(),
            bytes,
        }
    }
}
