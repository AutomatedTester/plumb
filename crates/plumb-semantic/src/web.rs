//! The semantic tree of a web page, built in the page by the probe in
//! `probe/web/src/tree.ts` and read over WebDriver BiDi.

use std::sync::Arc;

use async_trait::async_trait;
use plumb_browser::BrowserSession;
use plumb_protocol::{
    protocol::Node,
    tool::{ToolError, ToolResult},
};

use crate::TreeSource;

/// A [`TreeSource`] backed by the tree probe in a browser page.
pub struct WebTree {
    browser: Arc<dyn BrowserSession>,
}

impl WebTree {
    /// Installs the tree probe so it runs in every page the browser loads.
    pub async fn install(browser: Arc<dyn BrowserSession>) -> ToolResult<Self> {
        Ok(WebTree { browser })
    }
}

#[async_trait]
impl TreeSource for WebTree {
    async fn snapshot(&self) -> ToolResult<(u64, Node)> {
        let _ = &self.browser;
        Err(ToolError::NotImplemented("web tree"))
    }
    async fn hit_test(&self, _: f64, _: f64) -> ToolResult<Option<String>> {
        Err(ToolError::NotImplemented("web tree"))
    }
}
