//! The device a test runs on: locale, time zone and viewport, set for its
//! user context through BiDi emulation (`spec/world.md`, `device`).

use plumb_browser::bidi::BidiClient;
use plumb_protocol::{tool::ToolResult, world::Device};
use serde_json::{json, Value};

/// Sets `device` for every page in `user_context`, those open now and
/// those opened later; a page already loaded sees it from its next load.
/// A field left out keeps the browser's own setting. A value the browser
/// rejects, such as an unknown time zone, is a tool error naming it.
pub async fn emulate(bidi: &BidiClient, user_context: &str, device: &Device) -> ToolResult<()> {
    let scope = json!([user_context]);
    if let Some(locale) = &device.locale {
        command(
            bidi,
            "emulation.setLocaleOverride",
            json!({"locale": locale, "userContexts": scope}),
            locale,
        )
        .await?;
    }
    if let Some(timezone) = &device.timezone {
        command(
            bidi,
            "emulation.setTimezoneOverride",
            json!({"timezone": timezone, "userContexts": scope}),
            timezone,
        )
        .await?;
    }
    if let Some(v) = &device.viewport {
        let mut params = json!({
            "viewport": {"width": v.width, "height": v.height},
            "userContexts": scope,
        });
        if let Some(ratio) = v.device_pixel_ratio {
            params["devicePixelRatio"] = json!(ratio);
        }
        let what = format!("viewport {}x{}", v.width, v.height);
        command(bidi, "browsingContext.setViewport", params, &what).await?;
    }
    Ok(())
}

async fn command(bidi: &BidiClient, method: &str, params: Value, what: &str) -> ToolResult<()> {
    bidi.command(method, params).await.map(drop).map_err(|e| {
        plumb_protocol::tool::ToolError::Internal(format!("cannot emulate {what}: {e}"))
    })
}
