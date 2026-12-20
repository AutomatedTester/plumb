//! The semantic tree of a web page, built in the page by the probe in
//! `probe/web/src/tree.ts` and read over WebDriver BiDi through
//! [`BrowserSession`].
//!
//! The probe ships as `probe/web/generated/tree.js` (see `npm run bundle -w
//! probe/web`). [`preload_script`] wraps it in the preload function the
//! browser runs before any page script: it starts the tree probe on the
//! channel the browser hands it and registers `snapshot` and `hitTest`
//! handlers on `globalThis.__plumbProbe`, which
//! [`BrowserSession::probe_call`] calls.

use std::sync::Arc;

use async_trait::async_trait;
use plumb_browser::BrowserSession;
use plumb_protocol::{
    protocol::{Node, ProbeCommand},
    tool::{ToolError, ToolResult},
};
use serde_json::Value;

use crate::TreeSource;

/// The tree probe as a plain script that defines `var __plumbTree`, whose
/// `createTreeProbe` starts it.
pub const TREE_PROBE: &str = include_str!("../../../probe/web/generated/tree.js");

/// The preload function that installs the tree probe in every top-level
/// page.
///
/// `globalThis.__plumbProbe` is shared by every probe: an object with a
/// `handlers` map from command type to function and a `call(command)` that
/// dispatches on `command.type`. A probe creates it if it is missing and
/// adds its own handlers; it never replaces the object.
pub fn preload_script() -> String {
    format!(
        r#"(send) => {{
// Frames share the probe channel, and their diffs could not be told apart
// from the page's: only the top-level document builds a tree.
if (window !== window.top) return;
{TREE_PROBE}
const plumb = (globalThis.__plumbProbe ??= {{
  handlers: {{}},
  call(command) {{
    const handle = this.handlers[command.type];
    if (!handle) throw new Error(`the probe has no handler for ${{command.type}}`);
    return handle(command);
  }},
}});
const tree = __plumbTree.createTreeProbe(document, send);
plumb.handlers.snapshot = () => tree.snapshot();
plumb.handlers.hitTest = (command) => tree.hitTest(command.x, command.y);
}}"#
    )
}

/// A [`TreeSource`] backed by the tree probe in a browser page.
pub struct WebTree {
    browser: Arc<dyn BrowserSession>,
}

impl WebTree {
    /// Installs the tree probe so it runs in every page the browser loads
    /// from now on.
    pub async fn install(browser: Arc<dyn BrowserSession>) -> ToolResult<Self> {
        browser.add_preload_script(&preload_script()).await?;
        Ok(WebTree { browser })
    }

    async fn call(&self, command: ProbeCommand) -> ToolResult<Value> {
        let command = serde_json::to_value(command).map_err(internal)?;
        self.browser.probe_call(command).await
    }
}

fn internal(e: impl std::fmt::Display) -> ToolError {
    ToolError::Internal(e.to_string())
}

#[derive(serde::Deserialize)]
struct Snapshot {
    version: u64,
    root: Node,
}

#[async_trait]
impl TreeSource for WebTree {
    async fn snapshot(&self) -> ToolResult<(u64, Node)> {
        let reply = self.call(ProbeCommand::Snapshot).await?;
        let Snapshot { version, root } = serde_json::from_value(reply.clone())
            .map_err(|e| internal(format!("the probe's snapshot {reply}: {e}")))?;
        Ok((version, root))
    }

    async fn hit_test(&self, x: f64, y: f64) -> ToolResult<Option<String>> {
        let reply = self.call(ProbeCommand::HitTest { x, y }).await?;
        match reply {
            Value::Null => Ok(None),
            Value::String(id) => Ok(Some(id)),
            other => Err(internal(format!(
                "the probe's hit-test answer {other} is not an id"
            ))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_preload_script_carries_the_generated_probe() {
        let script = preload_script();
        assert!(script.starts_with("(send) => {"));
        assert!(script.contains("var __plumbTree"));
        assert!(script.trim_end().ends_with('}'));
    }
}

/// How the probe's tree and the browser's own accessibility tree differ on
/// one node.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Difference {
    /// The probe has the node with this role; the browser does not.
    OnlyInProbe,
    /// The browser has a node with this role that the probe does not.
    OnlyInBrowser,
    /// Both have the node, but the browser does not find it by this name.
    Name,
}

/// One place where the probe's tree and the browser's disagree, as recorded
/// on the timeline.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Disagreement {
    pub difference: Difference,
    pub role: String,
    pub name: String,
    /// The probe's node id, when the probe has the node.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node: Option<String>,
    /// Why the two trees are known to differ here; `None` is unexplained.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub explained: Option<String>,
}

/// Compares the probe's tree with the browser's own accessibility tree
/// through WebDriver BiDi's accessibility locator alone.
pub async fn cross_check(
    _bidi: &plumb_browser::bidi::BidiClient,
    _context: &str,
    _root: &Node,
) -> ToolResult<Vec<Disagreement>> {
    Err(ToolError::NotImplemented("cross-check"))
}
