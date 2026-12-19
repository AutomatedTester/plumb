//! Actions, settling and assertions: the part of the daemon a test talks to.
//!
//! Workstream W5 fills in [`Actor`]: resolve, check actionable, aim, press on
//! an unchanged tree version, confirm delivery, settle. Until then every call
//! answers with a tool error.

use plumb_browser::BrowserSession;
use plumb_protocol::{
    protocol::{ActPerformParams, ActPerformResult, AssertResult, AssertStateParams},
    tool::{ToolError, ToolResult},
};
use plumb_semantic::TreeSource;
use plumb_timeline::TimelineWriter;

/// Performs intents against one app, recording everything it does.
pub struct Actor<'a> {
    pub browser: &'a dyn BrowserSession,
    pub tree: &'a dyn TreeSource,
    pub timeline: &'a dyn TimelineWriter,
}

impl Actor<'_> {
    /// Runs the full input pipeline for one intent and replies with what
    /// changed in the tree.
    pub async fn perform(&self, _params: &ActPerformParams) -> ToolResult<ActPerformResult> {
        Err(ToolError::NotImplemented("act.perform"))
    }

    /// Reads the settled tree once and checks it. No retry.
    pub async fn assert_state(&self, _params: &AssertStateParams) -> ToolResult<AssertResult> {
        Err(ToolError::NotImplemented("assert.state"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use plumb_protocol::protocol::{Intent, Locator};

    #[tokio::test]
    async fn perform_is_a_tool_error_until_implemented() {
        let actor = Actor {
            browser: &plumb_browser::Unimplemented,
            tree: &plumb_semantic::Unimplemented,
            timeline: &plumb_timeline::Unimplemented,
        };
        let params = ActPerformParams {
            session: "s1".into(),
            intent: Intent::Tap,
            locator: Locator {
                role: Some("button".into()),
                ..Locator::default()
            },
            text: None,
        };
        assert_eq!(
            actor.perform(&params).await,
            Err(ToolError::NotImplemented("act.perform"))
        );
    }
}
