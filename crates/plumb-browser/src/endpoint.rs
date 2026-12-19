//! The BiDi endpoint: rung 1 of the adoption ladder.
//!
//! An existing WebDriver BiDi client connects to Plumb instead of to a
//! browser. Each connection gets its own daemon-owned Chrome; the client's
//! commands and the browser's replies and events pass through unchanged,
//! and the session is recorded as a timeline run:
//!
//! - each client command is an action event,
//!   `{source: "bidi", command, id, params}`, and its reply another,
//!   `{source: "bidi", reply_to, ok}` (plus `error` and `message` when it
//!   failed). Events that follow carry the cause `bidi-<id>`;
//! - network and log events, through [`crate::record::Recorder`], whether
//!   or not the client subscribed to them. The client only receives the
//!   events it subscribed to;
//! - a frame after each command that changes what is on screen
//!   (navigate, reload, history traversal, input).
//!
//! Runs through the endpoint have no probe, so they declare `wall-clock`
//! and `no-probe` nondeterminism.

use std::{net::SocketAddr, sync::Arc};

use plumb_protocol::tool::{ToolError, ToolResult};
use plumb_timeline::TimelineWriter;

use crate::chromium::LaunchOptions;

/// Makes the timeline writer for each new session.
pub type Timelines = Arc<dyn Fn() -> ToolResult<Arc<dyn TimelineWriter>> + Send + Sync>;

/// A listening BiDi endpoint.
pub struct Endpoint {
    _private: (),
}

impl std::fmt::Debug for Endpoint {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Endpoint").finish_non_exhaustive()
    }
}

impl Endpoint {
    /// Listens on `addr`, such as `127.0.0.1:0`.
    pub async fn bind(
        _addr: &str,
        _options: LaunchOptions,
        _timelines: Timelines,
    ) -> ToolResult<Self> {
        Err(ToolError::NotImplemented("bidi endpoint"))
    }

    /// The address it listens on.
    pub fn local_addr(&self) -> SocketAddr {
        unimplemented!()
    }

    /// The URL a BiDi client connects to: `ws://<addr>/session`.
    pub fn url(&self) -> String {
        format!("ws://{}/session", self.local_addr())
    }

    /// Waits for the next client session to end and its recording to be
    /// written, and returns how that went.
    pub async fn next_finished(&self) -> ToolResult<()> {
        Err(ToolError::NotImplemented("bidi endpoint"))
    }
}
