//! The semantic tree over a run: its state at any event, and what changed
//! between two events.
//!
//! Tree events (stream `tree`) carry one of two bodies, either inline or as
//! a blob reference whose bytes are that JSON:
//!
//! - `{"root": <Node>, "version": <n>}`: a full snapshot at tree version n.
//! - `{"diff": <TreeDiff>}`: ops that take the tree from `from_version` to
//!   `to_version`. The diff must start at the current version.

use plumb_protocol::{
    protocol::{Node, TreeDiff, TreeOp},
    tool::{ToolError, ToolResult},
};

/// The tree as it stood at some event.
#[derive(Debug, Clone, PartialEq)]
pub struct Tree {
    pub version: u64,
    pub root: Node,
}

/// What changed in the tree between two events.
#[derive(Debug, Clone, PartialEq)]
pub enum TreeChanges {
    /// Ops that turn the earlier tree into the later one.
    Diff(TreeDiff),
    /// The ops cannot say it: there was no tree at the earlier event, or
    /// the root itself was replaced (a navigation). Here is the later tree.
    Replaced(Tree),
}

/// Applies `ops` in order to the tree under `root`.
pub fn apply(_root: &mut Node, _ops: &[TreeOp]) -> ToolResult<()> {
    Err(ToolError::NotImplemented("timeline tree"))
}

/// Ops that turn `from` into `to`, or `None` if their roots differ.
pub fn diff(_from: &Tree, _to: &Tree) -> Option<TreeDiff> {
    None
}
