//! The semantic app model: one tree of what a user can perceive and do.
//!
//! Workstream W4 implements [`TreeSource`] for web and [`resolve`]. Until then
//! both answer with a tool error.

use async_trait::async_trait;
use plumb_protocol::{
    protocol::{Candidate, Locator, Node, TreeDiff},
    tool::{ToolError, ToolResult},
};

/// Where the tree comes from: in-page script, or the engine itself.
#[async_trait]
pub trait TreeSource: Send + Sync {
    /// The whole current tree and its version.
    async fn snapshot(&self) -> ToolResult<(u64, Node)>;
    /// The id of the node a hit-test at this point returns, if any.
    async fn hit_test(&self, x: f64, y: f64) -> ToolResult<Option<String>>;
}

/// What resolving a locator against a tree produced.
#[derive(Debug, Clone, PartialEq)]
pub enum Resolution {
    /// Exactly one node matched.
    One(String),
    /// Nothing matched.
    None,
    /// More than one matched. Each candidate carries the shortest locator
    /// that would pick it alone.
    Ambiguous(Vec<Candidate>),
}

/// Resolves a locator against a tree. Ambiguity is an error, never a coin toss.
pub fn resolve(_tree: &Node, _locator: &Locator) -> ToolResult<Resolution> {
    Err(ToolError::NotImplemented("locator resolution"))
}

/// The latest tree the daemon knows for a page, and its version.
#[derive(Debug, Clone, PartialEq)]
pub struct TreeStore {
    version: u64,
    root: Node,
}

impl TreeStore {
    pub fn new(version: u64, root: Node) -> Self {
        TreeStore { version, root }
    }
    pub fn version(&self) -> u64 {
        self.version
    }
    pub fn root(&self) -> &Node {
        &self.root
    }
    pub fn find(&self, _id: &str) -> Option<&Node> {
        None
    }
    pub fn replace(&mut self, _version: u64, _root: Node) {}
    pub fn apply(&mut self, _diff: &TreeDiff) -> ToolResult<()> {
        Err(ToolError::NotImplemented("tree store"))
    }
}

/// The ops that turn `old` into `new`.
pub fn diff_trees(_from: u64, _to: u64, _old: &Node, _new: &Node) -> ToolResult<TreeDiff> {
    Err(ToolError::NotImplemented("tree diff"))
}

/// The stub every caller uses until W4 lands.
#[derive(Debug, Default)]
pub struct Unimplemented;

const NI: ToolError = ToolError::NotImplemented("tree source");

#[async_trait]
impl TreeSource for Unimplemented {
    async fn snapshot(&self) -> ToolResult<(u64, Node)> {
        Err(NI)
    }
    async fn hit_test(&self, _: f64, _: f64) -> ToolResult<Option<String>> {
        Err(NI)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use plumb_protocol::protocol::Bounds;

    #[tokio::test]
    async fn the_stubs_report_tool_errors() {
        assert_eq!(Unimplemented.snapshot().await, Err(NI));
        let root = Node {
            id: "n0".into(),
            role: "document".into(),
            name: String::new(),
            value: None,
            states: vec![],
            actions: vec![],
            bounds: Bounds {
                x: 0.0,
                y: 0.0,
                width: 0.0,
                height: 0.0,
            },
            owner: None,
            children: vec![],
        };
        assert!(resolve(&root, &Locator::default()).is_err());
    }
}
