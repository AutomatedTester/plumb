//! Snapshots of a user context's browser state (`spec/world.md`,
//! "Snapshots"): cookies, local and session storage, and IndexedDB.

use plumb_browser::bidi::BidiClient;
use plumb_protocol::{
    protocol::SnapshotState,
    tool::{ToolError, ToolResult},
};

/// The browser state of `user_context`.
pub async fn capture(bidi: &BidiClient, user_context: &str) -> ToolResult<SnapshotState> {
    let _ = (bidi, user_context);
    Err(ToolError::NotImplemented("snapshot"))
}

/// Puts `state` into `user_context`, before the app opens in `context`.
pub async fn restore(
    bidi: &BidiClient,
    user_context: &str,
    context: &str,
    state: &SnapshotState,
) -> ToolResult<()> {
    let _ = (bidi, user_context, context, state);
    Err(ToolError::NotImplemented("snapshot"))
}
