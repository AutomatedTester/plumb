//! The device a test runs on: locale, time zone and viewport, set for its
//! user context through BiDi emulation (`spec/world.md`, `device`).

use plumb_browser::bidi::BidiClient;
use plumb_protocol::{tool::ToolResult, world::Device};

/// Sets `device` for every page in `user_context`, those open now and
/// those opened later. A field left out keeps the browser's own setting.
pub async fn emulate(bidi: &BidiClient, user_context: &str, device: &Device) -> ToolResult<()> {
    let _ = (bidi, user_context, device);
    Err(plumb_protocol::tool::ToolError::NotImplemented("device"))
}
