//! Records what the browser does into a run's timeline.
//!
//! A [`Recorder`] turns BiDi network and log events into timeline events as
//! they arrive, and stores frames it is handed as content-addressed blobs.
//!
//! | BiDi event | Stream | Body |
//! | --- | --- | --- |
//! | `network.beforeRequestSent` | network | `{phase: "request", request, method, url}` |
//! | `network.responseCompleted` | network | `{phase: "response", request, method, url, status, mime_type}` |
//! | `network.fetchError` | network | `{phase: "error", request, method, url, error}` |
//! | `log.entryAdded` | log | `{level, text, source}` (`source` is `console` or `javascript`) |
//!
//! Frames are `{blob, media_type: "image/png"}` on the frame stream. Every
//! event carries the cause set with [`Recorder::set_cause`], if any.

use std::sync::Arc;

use plumb_protocol::tool::{ToolError, ToolResult};
use plumb_timeline::TimelineWriter;
use tokio::sync::broadcast;

use crate::bidi::{BidiClient, BidiEvent};

/// The BiDi events a recorder needs. Subscribe to them with
/// [`subscribe`] before handing the event stream to [`Recorder::start`].
pub const EVENTS: [&str; 4] = [
    "network.beforeRequestSent",
    "network.responseCompleted",
    "network.fetchError",
    "log.entryAdded",
];

/// Asks the remote end to send [`EVENTS`] for one browsing context.
pub async fn subscribe(_bidi: &BidiClient, _context: &str) -> ToolResult<()> {
    Err(ToolError::NotImplemented("record::subscribe"))
}

/// Writes browser events into a timeline until stopped.
#[derive(Debug)]
pub struct Recorder {
    _private: (),
}

impl Recorder {
    /// Starts recording from `events`, which should be subscribed before
    /// the remote end is asked to send them, so nothing is missed.
    pub fn start(
        _events: broadcast::Receiver<BidiEvent>,
        _writer: Arc<dyn TimelineWriter>,
    ) -> Self {
        Self { _private: () }
    }

    /// Attributes every following event to this action, or to none.
    pub fn set_cause(&self, _cause: Option<String>) {}

    /// Stores a PNG frame and appends it to the frame stream.
    pub fn frame(&self, _png: &[u8]) -> ToolResult<u64> {
        Err(ToolError::NotImplemented("record::frame"))
    }

    /// Records every event already received, then stops. Returns the first
    /// failure to write, if any.
    pub async fn stop(self) -> ToolResult<()> {
        Err(ToolError::NotImplemented("record::stop"))
    }
}
