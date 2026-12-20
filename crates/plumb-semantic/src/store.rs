//! The daemon-side copy of a page's tree.

use std::collections::HashSet;

use plumb_protocol::{
    protocol::{Node, TreeDiff, TreeOp},
    tool::{ToolError, ToolResult},
};

use crate::{unique_ids, walk};

/// The latest tree the daemon knows for a page, and its version.
#[derive(Debug, Clone, PartialEq)]
pub struct TreeStore {
    version: u64,
    root: Node,
}

impl TreeStore {
    /// A store holding this snapshot. Every node id must be unique.
    pub fn new(version: u64, root: Node) -> ToolResult<Self> {
        unique_ids(&root)?;
        Ok(TreeStore { version, root })
    }

    pub fn version(&self) -> u64 {
        self.version
    }

    pub fn root(&self) -> &Node {
        &self.root
    }

    /// The node with this id, at any depth.
    pub fn find(&self, id: &str) -> Option<&Node> {
        find(&self.root, id)
    }

    /// Swaps in a fresh snapshot, as after a resync.
    /// Every node id must be unique; a rejected snapshot changes nothing.
    pub fn replace(&mut self, version: u64, root: Node) -> ToolResult<()> {
        unique_ids(&root)?;
        self.version = version;
        self.root = root;
        Ok(())
    }

    /// Applies a diff from the current version. Either every op applies or
    /// none does; a diff from any other version is a tool error, after which
    /// the caller takes a fresh snapshot. A diff must go forward, except a
    /// navigation's (a lone root op), which restarts the version.
    pub fn apply(&mut self, diff: &TreeDiff) -> ToolResult<()> {
        if diff.from_version != self.version {
            return Err(err(format!(
                "diff from version {} does not apply to version {}",
                diff.from_version, self.version
            )));
        }
        // A lone root op is a navigation: the new page's probe numbers its
        // versions from 1 again, so its diff may go backwards.
        let restart = matches!(diff.ops.as_slice(), [TreeOp::Root { .. }]);
        if !restart && diff.ops.iter().any(|o| matches!(o, TreeOp::Root { .. })) {
            return Err(err("a root op must be the only op in its diff".into()));
        }
        if restart && diff.to_version == 0 {
            return Err(err("a root diff must go to version 1 or later".into()));
        }
        if !restart && diff.to_version <= diff.from_version {
            return Err(err(format!(
                "diff goes from version {} to {}, not forward",
                diff.from_version, diff.to_version
            )));
        }
        let mut root = self.root.clone();
        let mut ids = unique_ids(&root)?;
        for op in &diff.ops {
            apply_op(&mut root, &mut ids, op)?;
        }
        self.root = root;
        self.version = diff.to_version;
        Ok(())
    }
}

fn err(msg: String) -> ToolError {
    ToolError::Internal(msg)
}

fn ids_of(root: &Node) -> HashSet<String> {
    let mut all = Vec::new();
    walk(root, &mut all);
    all.into_iter().map(|n| n.id.clone()).collect()
}

fn find<'a>(node: &'a Node, id: &str) -> Option<&'a Node> {
    if node.id == id {
        return Some(node);
    }
    node.children.iter().find_map(|c| find(c, id))
}

fn find_mut<'a>(node: &'a mut Node, id: &str) -> Option<&'a mut Node> {
    if node.id == id {
        return Some(node);
    }
    node.children.iter_mut().find_map(|c| find_mut(c, id))
}

/// Removes the node with this id from under `node`, returning it.
fn take(node: &mut Node, id: &str) -> Option<Node> {
    if let Some(i) = node.children.iter().position(|c| c.id == id) {
        return Some(node.children.remove(i));
    }
    node.children.iter_mut().find_map(|c| take(c, id))
}

fn apply_op(root: &mut Node, ids: &mut HashSet<String>, op: &TreeOp) -> ToolResult<()> {
    match op {
        TreeOp::Add {
            parent,
            index,
            node,
        } => {
            let added = {
                let mut all = Vec::new();
                walk(node, &mut all);
                all
            };
            let mut fresh = HashSet::new();
            for n in &added {
                if ids.contains(&n.id) || !fresh.insert(n.id.clone()) {
                    return Err(err(format!("add: node id {} is already in the tree", n.id)));
                }
            }
            let p =
                find_mut(root, parent).ok_or_else(|| err(format!("add: no parent {parent}")))?;
            let i = usize::try_from(*index)
                .ok()
                .filter(|i| *i <= p.children.len())
                .ok_or_else(|| {
                    err(format!(
                        "add: index {index} is past the {} children of {parent}",
                        p.children.len()
                    ))
                })?;
            p.children.insert(i, node.clone());
            ids.extend(fresh);
        }
        TreeOp::Root { node } => {
            *ids = unique_ids(node)?;
            *root = node.clone();
        }
        TreeOp::Remove { id } => {
            if *id == root.id {
                return Err(err("remove: the root cannot be removed".into()));
            }
            let gone = take(root, id).ok_or_else(|| err(format!("remove: no node {id}")))?;
            for n in ids_of(&gone) {
                ids.remove(&n);
            }
        }
        TreeOp::Change { id, fields } => {
            let n = find_mut(root, id).ok_or_else(|| err(format!("change: no node {id}")))?;
            if let Some(v) = &fields.role {
                n.role.clone_from(v);
            }
            if let Some(v) = &fields.name {
                n.name.clone_from(v);
            }
            if let Some(v) = &fields.value {
                n.value = Some(v.clone());
            }
            if let Some(v) = &fields.states {
                n.states.clone_from(v);
            }
            if let Some(v) = &fields.actions {
                n.actions.clone_from(v);
            }
            if let Some(v) = fields.bounds {
                n.bounds = v;
            }
        }
    }
    Ok(())
}
