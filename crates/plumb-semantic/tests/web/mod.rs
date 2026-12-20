//! Loads pages into a real browser through Plumb's own BiDi driver, with
//! the web tree probe installed, and reads the tree back.

#![allow(dead_code)]

use std::{future::Future, sync::Arc, time::Duration};

use plumb_browser::{
    browser::{Browser, LaunchOptions},
    BrowserSession,
};
use plumb_protocol::protocol::{Node, ProbeMessage};
use plumb_semantic::web::WebTree;
use serde_json::json;
use tokio::time::timeout;

pub async fn within<T>(f: impl Future<Output = T>) -> T {
    timeout(Duration::from_secs(60), f)
        .await
        .expect("timed out")
}

/// One browser tab with the tree probe installed.
pub struct Page {
    pub browser: Arc<Browser>,
    pub tree: WebTree,
}

impl Page {
    /// Launches the browser `PLUMB_BROWSER` names (Chrome by default) with
    /// an 800x600 viewport. `None` (and the test passes) when that browser
    /// is not configured, unless `PLUMB_REQUIRE_BROWSER` is set, as in CI.
    pub async fn launch() -> Option<Self> {
        let options = match LaunchOptions::try_from_env() {
            Ok(options) => options,
            Err(missing) => {
                assert!(
                    std::env::var_os("PLUMB_REQUIRE_BROWSER").is_none(),
                    "PLUMB_REQUIRE_BROWSER is set but {missing}"
                );
                eprintln!("skipped: {missing}");
                return None;
            }
        };
        let browser = Arc::new(within(Browser::launch(&options)).await.unwrap());
        within(browser.bidi().command(
            "browsingContext.setViewport",
            json!({"context": browser.context(), "viewport": {"width": 800, "height": 600}}),
        ))
        .await
        .unwrap();
        let tree = within(WebTree::install(browser.clone())).await.unwrap();
        Some(Page { browser, tree })
    }

    /// Navigates to a page holding `html`.
    pub async fn load(&self, html: &str) {
        let url = format!("data:text/html;charset=utf-8,{}", percent_encode(html));
        within(self.browser.navigate(&url)).await.unwrap();
    }

    /// Runs script in the page, awaiting it.
    pub async fn eval(&self, body: &str) {
        let result = within(self.browser.bidi().command(
            "script.evaluate",
            json!({
                "expression": format!("(async () => {{ {body} }})()"),
                "target": {"context": self.browser.context()},
                "awaitPromise": true,
            }),
        ))
        .await
        .unwrap();
        assert_ne!(result["type"], "exception", "{result}");
    }

    /// Evaluates an expression in the page and returns it as a string.
    pub async fn eval_value(&self, expression: &str) -> String {
        let result = within(self.browser.bidi().command(
            "script.evaluate",
            json!({
                "expression": format!("String({expression})"),
                "target": {"context": self.browser.context()},
                "awaitPromise": true,
            }),
        ))
        .await
        .unwrap();
        assert_ne!(result["type"], "exception", "{result}");
        result["result"]["value"]
            .as_str()
            .unwrap_or_default()
            .to_owned()
    }

    /// Types text with real key input.
    pub async fn type_text(&self, text: &str) {
        let actions: Vec<_> = text
            .chars()
            .flat_map(|c| {
                [
                    json!({"type": "keyDown", "value": c.to_string()}),
                    json!({"type": "keyUp", "value": c.to_string()}),
                ]
            })
            .collect();
        within(
            self.browser
                .perform_input(json!([{"type": "key", "id": "keyboard", "actions": actions}])),
        )
        .await
        .unwrap();
    }

    /// Moves the mouse with real pointer input.
    pub async fn move_pointer(&self, x: i64, y: i64) {
        within(self.browser.perform_input(json!([{
            "type": "pointer",
            "id": "mouse",
            "parameters": {"pointerType": "mouse"},
            "actions": [{"type": "pointerMove", "x": x, "y": y}],
        }])))
        .await
        .unwrap();
    }

    pub async fn next_message(&self) -> plumb_protocol::tool::ToolResult<ProbeMessage> {
        self.browser.next_probe_message().await
    }

    pub async fn close(self) {
        drop(self.tree);
        let browser = Arc::try_unwrap(self.browser).expect("the page holds the only browser");
        within(browser.close()).await.unwrap();
    }
}

fn percent_encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// One line per node: role "name" = "value" [states] {actions}.
pub fn outline(node: &Node, depth: usize, out: &mut Vec<String>) {
    let mut line = format!("{}{} {:?}", "  ".repeat(depth), node.role, node.name);
    if let Some(v) = &node.value {
        line.push_str(&format!(" = {v:?}"));
    }
    if !node.states.is_empty() {
        line.push_str(&format!(" [{}]", node.states.join(" ")));
    }
    if !node.actions.is_empty() {
        line.push_str(&format!(" {{{}}}", node.actions.join(" ")));
    }
    out.push(line);
    for c in &node.children {
        outline(c, depth + 1, out);
    }
}

/// The outline of everything under the document.
pub fn outline_children(root: &Node) -> String {
    let mut out = Vec::new();
    for c in &root.children {
        outline(c, 0, &mut out);
    }
    out.join("\n")
}

pub fn find<'a>(node: &'a Node, role: &str, name: &str) -> Option<&'a Node> {
    if node.role == role && node.name == name {
        return Some(node);
    }
    node.children.iter().find_map(|c| find(c, role, name))
}

pub fn centre(node: &Node) -> (f64, f64) {
    (
        node.bounds.x + node.bounds.width / 2.0,
        node.bounds.y + node.bounds.height / 2.0,
    )
}
