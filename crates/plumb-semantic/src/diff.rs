//! Turns one tree into another as ops a [`crate::TreeStore`] can apply.
//!
//! Nodes are matched by id. Removes come first, then adds and changes in
//! document order of the new tree, each add at its final index. A node that
//! changed parent, changed order among its kept siblings, or changed in a way
//! [`NodeFields`] cannot say (a cleared value, a new owner) is removed and
//! added again with its subtree.

use std::collections::{HashMap, HashSet};

use plumb_protocol::{
    protocol::{Node, NodeFields, TreeDiff, TreeOp},
    tool::{ToolError, ToolResult},
};

/// The diff from `old` at version `from` to `new` at version `to`.
pub fn diff_trees(from: u64, to: u64, old: &Node, new: &Node) -> ToolResult<TreeDiff> {
    if old.id != new.id {
        return Err(ToolError::Internal(format!(
            "cannot diff trees with different roots ({} and {})",
            old.id, new.id
        )));
    }
    let old_parents = parents(old);
    let new_parents = parents(new);
    let old_nodes = by_id(old);

    let mut replaced = HashSet::new();
    mark_replaced(new, &old_parents, &new_parents, &old_nodes, &mut replaced);
    if replaced.contains(new.id.as_str()) {
        return Err(ToolError::Internal(format!(
            "the root {} changed in a way a diff cannot say",
            new.id
        )));
    }

    let mut ops = Vec::new();
    removes(old, &new_parents, &replaced, &mut ops);
    adds_and_changes(new, &old_nodes, &replaced, &mut ops);
    Ok(TreeDiff {
        from_version: from,
        to_version: to,
        ops,
    })
}

fn parents(root: &Node) -> HashMap<&str, Option<&str>> {
    fn go<'a>(n: &'a Node, parent: Option<&'a str>, out: &mut HashMap<&'a str, Option<&'a str>>) {
        out.insert(&n.id, parent);
        for c in &n.children {
            go(c, Some(&n.id), out);
        }
    }
    let mut out = HashMap::new();
    go(root, None, &mut out);
    out
}

fn by_id(root: &Node) -> HashMap<&str, &Node> {
    let mut all = Vec::new();
    crate::walk(root, &mut all);
    all.into_iter().map(|n| (n.id.as_str(), n)).collect()
}

/// Marks the nodes of `new` that have an old copy but must be removed and
/// added again rather than changed in place.
fn mark_replaced<'a>(
    n: &'a Node,
    old_parents: &HashMap<&str, Option<&str>>,
    new_parents: &HashMap<&str, Option<&str>>,
    old_nodes: &HashMap<&str, &Node>,
    out: &mut HashSet<&'a str>,
) {
    if let Some(o) = old_nodes.get(n.id.as_str()) {
        let cleared_value = o.value.is_some() && n.value.is_none();
        if cleared_value
            || o.owner != n.owner
            || old_parents[n.id.as_str()] != new_parents[n.id.as_str()]
        {
            out.insert(&n.id);
        }
        // Kept children must keep their relative order, or they move.
        let kept = |kids: &'a [Node], parent: &str| -> Vec<&'a str> {
            kids.iter()
                .map(|c| c.id.as_str())
                .filter(|id| {
                    old_parents.get(id).copied().flatten() == Some(parent)
                        && new_parents.get(id).copied().flatten() == Some(parent)
                })
                .collect()
        };
        let new_order = kept(&n.children, &n.id);
        let old_order: Vec<&str> = o
            .children
            .iter()
            .map(|c| c.id.as_str())
            .filter(|id| new_order.contains(id))
            .collect();
        if old_order != new_order {
            out.extend(new_order);
        }
    }
    for c in &n.children {
        mark_replaced(c, old_parents, new_parents, old_nodes, out);
    }
}

fn removes(
    old: &Node,
    new_parents: &HashMap<&str, Option<&str>>,
    replaced: &HashSet<&str>,
    ops: &mut Vec<TreeOp>,
) {
    for c in &old.children {
        if !new_parents.contains_key(c.id.as_str()) || replaced.contains(c.id.as_str()) {
            ops.push(TreeOp::Remove { id: c.id.clone() });
        } else {
            removes(c, new_parents, replaced, ops);
        }
    }
}

fn adds_and_changes(
    new: &Node,
    old_nodes: &HashMap<&str, &Node>,
    replaced: &HashSet<&str>,
    ops: &mut Vec<TreeOp>,
) {
    if let Some(fields) = old_nodes.get(new.id.as_str()).and_then(|o| changed(o, new)) {
        ops.push(TreeOp::Change {
            id: new.id.clone(),
            fields,
        });
    }
    for (i, c) in new.children.iter().enumerate() {
        if !old_nodes.contains_key(c.id.as_str()) || replaced.contains(c.id.as_str()) {
            ops.push(TreeOp::Add {
                parent: new.id.clone(),
                index: i as u64,
                node: c.clone(),
            });
        } else {
            adds_and_changes(c, old_nodes, replaced, ops);
        }
    }
}

fn changed(old: &Node, new: &Node) -> Option<NodeFields> {
    fn diff<T: PartialEq + Clone>(a: &T, b: &T) -> Option<T> {
        (a != b).then(|| b.clone())
    }
    let fields = NodeFields {
        role: diff(&old.role, &new.role),
        name: diff(&old.name, &new.name),
        value: if old.value != new.value {
            new.value.clone()
        } else {
            None
        },
        states: diff(&old.states, &new.states),
        actions: diff(&old.actions, &new.actions),
        bounds: diff(&old.bounds, &new.bounds),
    };
    (fields != NodeFields::default()).then_some(fields)
}
