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
}
