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
plumb.tree = tree;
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

/// Roles the cross-check always asks the browser about, so that a node the
/// probe misses or mis-roles shows up even when the probe has no node of
/// that role at all.
const CHECKED_ROLES: &[&str] = &[
    "alertdialog",
    "article",
    "banner",
    "button",
    "caption",
    "cell",
    "checkbox",
    "columnheader",
    "combobox",
    "complementary",
    "contentinfo",
    "dialog",
    "figure",
    "form",
    "group",
    "heading",
    "img",
    "link",
    "list",
    "listbox",
    "listitem",
    "main",
    "menu",
    "menubar",
    "menuitem",
    "navigation",
    "option",
    "paragraph",
    "progressbar",
    "radio",
    "region",
    "row",
    "rowgroup",
    "rowheader",
    "searchbox",
    "separator",
    "slider",
    "spinbutton",
    "status",
    "switch",
    "tab",
    "table",
    "tablist",
    "tabpanel",
    "textbox",
];

/// The role name Chromium's accessibility locator uses for a WAI-ARIA role.
fn browser_role(role: &str) -> &str {
    match role {
        "img" => "image",
        other => other,
    }
}

#[derive(serde::Deserialize)]
struct Identified {
    id: Option<String>,
    label: String,
    explained: Option<String>,
}

/// Compares the probe's tree with the browser's own accessibility tree
/// through WebDriver BiDi's accessibility locator alone.
///
/// For every role in the tree, and every role in a fixed list, it asks the
/// browser for its nodes of that role and maps them to the probe's ids in
/// the page. A node only one side has under that role is a disagreement,
/// and so is a named node the browser does not find by that name. The probe
/// explains each disagreement it knows the reason for. `root` must be the
/// tree the probe holds now (its latest snapshot).
pub async fn cross_check(
    bidi: &plumb_browser::bidi::BidiClient,
    context: &str,
    root: &Node,
) -> ToolResult<Vec<Disagreement>> {
    use std::collections::{BTreeMap, BTreeSet};

    let mut all = Vec::new();
    crate::walk(root, &mut all);
    let mut ours: BTreeMap<&str, Vec<&Node>> = BTreeMap::new();
    for n in all.into_iter().skip(1).filter(|n| n.role != "text") {
        ours.entry(n.role.as_str()).or_default().push(n);
    }
    let roles: BTreeSet<&str> = ours
        .keys()
        .copied()
        .chain(CHECKED_ROLES.iter().copied())
        .collect();

    let mut out = Vec::new();
    for role in roles {
        let mine = ours.get(role).map(Vec::as_slice).unwrap_or_default();
        let theirs = locate(bidi, context, role, None).await?;
        let found: BTreeSet<&str> = theirs.iter().filter_map(|t| t.id.as_deref()).collect();
        for t in theirs.iter().filter(|t| {
            t.id.as_ref()
                .map_or(true, |id| !mine.iter().any(|n| n.id == *id))
        }) {
            out.push(Disagreement {
                difference: Difference::OnlyInBrowser,
                role: role.to_owned(),
                name: t.label.clone(),
                node: t.id.clone(),
                explained: t.explained.clone(),
            });
        }
        let mut by_name: BTreeMap<&str, Vec<&Node>> = BTreeMap::new();
        for n in mine {
            if !found.contains(n.id.as_str()) {
                out.push(Disagreement {
                    difference: Difference::OnlyInProbe,
                    role: role.to_owned(),
                    name: n.name.clone(),
                    node: Some(n.id.clone()),
                    explained: explain(bidi, context, &n.id, role, "role").await?,
                });
            } else if !n.name.is_empty() {
                by_name.entry(n.name.as_str()).or_default().push(n);
            }
        }
        for (name, nodes) in by_name {
            let named = locate(bidi, context, role, Some(name)).await?;
            let named: BTreeSet<&str> = named.iter().filter_map(|t| t.id.as_deref()).collect();
            for n in nodes.into_iter().filter(|n| !named.contains(n.id.as_str())) {
                out.push(Disagreement {
                    difference: Difference::Name,
                    role: role.to_owned(),
                    name: n.name.clone(),
                    node: Some(n.id.clone()),
                    explained: explain(bidi, context, &n.id, role, "name").await?,
                });
            }
        }
    }
    Ok(out)
}

/// The browser's nodes with this role (and name), identified by the probe.
async fn locate(
    bidi: &plumb_browser::bidi::BidiClient,
    context: &str,
    role: &str,
    name: Option<&str>,
) -> ToolResult<Vec<Identified>> {
    let mut value = serde_json::json!({ "role": browser_role(role) });
    if let Some(name) = name {
        value["name"] = serde_json::json!(name);
    }
    let found = bidi
        .command(
            "browsingContext.locateNodes",
            serde_json::json!({
                "context": context,
                "locator": {"type": "accessibility", "value": value},
            }),
        )
        .await?;
    let nodes: Vec<Value> = found["nodes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|n| n["sharedId"].as_str())
        .map(|id| serde_json::json!({"sharedId": id}))
        .collect();
    if nodes.is_empty() {
        return Ok(Vec::new());
    }
    let reply = call(
        bidi,
        context,
        "(...elements) => JSON.stringify(globalThis.__plumbProbe.tree.identify(elements))",
        nodes,
    )
    .await?;
    serde_json::from_value(reply).map_err(|e| internal(format!("the probe's identify answer: {e}")))
}

async fn explain(
    bidi: &plumb_browser::bidi::BidiClient,
    context: &str,
    id: &str,
    role: &str,
    kind: &str,
) -> ToolResult<Option<String>> {
    let args = [id, role, kind]
        .iter()
        .map(|v| serde_json::json!({"type": "string", "value": v}))
        .collect();
    let reply = call(
        bidi,
        context,
        "(id, role, kind) => JSON.stringify(globalThis.__plumbProbe.tree.explain(id, role, kind))",
        args,
    )
    .await?;
    Ok(reply.as_str().map(str::to_owned))
}

/// Calls a function in the page whose answer is JSON text, and parses it.
async fn call(
    bidi: &plumb_browser::bidi::BidiClient,
    context: &str,
    function: &str,
    arguments: Vec<Value>,
) -> ToolResult<Value> {
    let result = bidi
        .command(
            "script.callFunction",
            serde_json::json!({
                "functionDeclaration": function,
                "arguments": arguments,
                "target": {"context": context},
                "awaitPromise": false,
            }),
        )
        .await?;
    if result["type"] == "exception" {
        return Err(internal(format!(
            "the probe threw: {}",
            result["exceptionDetails"]["text"]
        )));
    }
    let text = result["result"]["value"]
        .as_str()
        .ok_or_else(|| internal(format!("the probe's answer is not JSON text: {result}")))?;
    serde_json::from_str(text).map_err(|e| internal(format!("the probe's answer: {e}")))
}
