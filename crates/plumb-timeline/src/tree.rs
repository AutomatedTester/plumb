//! The semantic tree over a run: its state at any event, and what changed
//! between two events.
//!
//! Tree events (stream `tree`) carry one of two bodies, either inline or as
//! a blob reference whose bytes are that JSON:
//!
//! - `{"root": <Node>, "version": <n>}`: a full snapshot at tree version n.
//! - `{"diff": <TreeDiff>}`: ops that take the tree from `from_version` to
//!   `to_version`. The diff must start at the current version.

use std::collections::{HashMap, HashSet};

use plumb_protocol::{
    protocol::{Node, NodeFields, TreeDiff, TreeOp},
    timeline::{Event, Stream},
    tool::{ToolError, ToolResult},
};
use serde::Deserialize;
use serde_json::Value;

use crate::Hash;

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

/// Applies `ops` in order to the tree under `root`. An op on a missing
/// node, an out-of-range index, a duplicate id or removing the root is a
/// tool error, and leaves `root` partly changed.
pub fn apply(root: &mut Node, ops: &[TreeOp]) -> ToolResult<()> {
    for op in ops {
        apply_one(root, op)?;
    }
    Ok(())
}

fn bad(msg: String) -> ToolError {
    ToolError::Internal(format!("tree op: {msg}"))
}

fn apply_one(root: &mut Node, op: &TreeOp) -> ToolResult<()> {
    match op {
        TreeOp::Add {
            parent,
            index,
            node,
        } => {
            let mut existing = HashSet::new();
            collect_ids(root, &mut existing);
            let mut added = vec![];
            collect_ids_vec(node, &mut added);
            for id in added {
                if !existing.insert(id) {
                    return Err(bad(format!("add of {id}, which already exists")));
                }
            }
            let p =
                find_mut(root, parent).ok_or_else(|| bad(format!("add under missing {parent}")))?;
            let index = usize::try_from(*index)
                .ok()
                .filter(|&i| i <= p.children.len())
                .ok_or_else(|| {
                    bad(format!(
                        "add at {index} under {parent}, which has {} children",
                        p.children.len()
                    ))
                })?;
            p.children.insert(index, node.clone());
        }
        TreeOp::Remove { id } => {
            if *id == root.id {
                return Err(bad(format!("remove of the root {id}")));
            }
            remove(root, id).ok_or_else(|| bad(format!("remove of missing {id}")))?;
        }
        TreeOp::Root { node } => {
            if let Some(id) = duplicate_id(node) {
                return Err(bad(format!("root repeats node id {id}")));
            }
            *root = node.clone();
        }
        TreeOp::Change { id, fields } => {
            let n = find_mut(root, id).ok_or_else(|| bad(format!("change of missing {id}")))?;
            let f = fields.clone();
            if let Some(v) = f.role {
                n.role = v;
            }
            if let Some(v) = f.name {
                n.name = v;
            }
            if let Some(v) = f.value {
                n.value = Some(v);
            }
            if let Some(v) = f.states {
                n.states = v;
            }
            if let Some(v) = f.actions {
                n.actions = v;
            }
            if let Some(v) = f.bounds {
                n.bounds = v;
            }
        }
    }
    Ok(())
}

fn collect_ids<'a>(n: &'a Node, out: &mut HashSet<&'a str>) {
    out.insert(&n.id);
    for c in &n.children {
        collect_ids(c, out);
    }
}

/// The first id that appears twice in the tree, if any.
fn duplicate_id(n: &Node) -> Option<&str> {
    let mut ids = vec![];
    collect_ids_vec(n, &mut ids);
    let mut seen = HashSet::new();
    ids.into_iter().find(|id| !seen.insert(*id))
}

fn collect_ids_vec<'a>(n: &'a Node, out: &mut Vec<&'a str>) {
    out.push(&n.id);
    for c in &n.children {
        collect_ids_vec(c, out);
    }
}

fn find_mut<'a>(n: &'a mut Node, id: &str) -> Option<&'a mut Node> {
    if n.id == id {
        return Some(n);
    }
    n.children.iter_mut().find_map(|c| find_mut(c, id))
}

/// Removes the node `id` below `n` and returns it with its subtree.
fn remove(n: &mut Node, id: &str) -> Option<Node> {
    if let Some(i) = n.children.iter().position(|c| c.id == id) {
        return Some(n.children.remove(i));
    }
    n.children.iter_mut().find_map(|c| remove(c, id))
}

/// Ops that turn `from` into `to`, or `None` when ops cannot say it: the
/// roots differ, the root lost its value or changed owner, or either tree
/// repeats an id.
pub fn diff(from: &Tree, to: &Tree) -> Option<TreeDiff> {
    if from.root.id != to.root.id
        || needs_replace(&from.root, &to.root)
        || duplicate_id(&from.root).is_some()
        || duplicate_id(&to.root).is_some()
    {
        return None;
    }
    let mut parents = HashMap::new();
    index(&to.root, None, &mut parents);

    let mut work = from.root.clone();
    let mut ops = vec![];

    // Remove every node that is gone, moved to another parent, or changed
    // in a way NodeFields cannot carry. Pre-order, so a removed subtree's
    // descendants need no ops of their own.
    let mut doomed = vec![];
    find_doomed(&from.root, &parents, &mut doomed);
    for id in doomed {
        remove(&mut work, &id);
        ops.push(TreeOp::Remove { id });
    }

    // Now every node left sits under its final parent; put children in
    // order, adding what is missing and changing what differs.
    sync(&mut work, &to.root, &mut ops);
    if work != to.root {
        return None;
    }

    Some(TreeDiff {
        from_version: from.version,
        to_version: to.version,
        ops,
    })
}

/// Maps each id in the tree to its parent id and node.
fn index<'a>(
    n: &'a Node,
    parent: Option<&'a str>,
    out: &mut HashMap<&'a str, (Option<&'a str>, &'a Node)>,
) {
    out.insert(&n.id, (parent, n));
    for c in &n.children {
        index(c, Some(&n.id), out);
    }
}

fn needs_replace(a: &Node, b: &Node) -> bool {
    (a.value.is_some() && b.value.is_none()) || a.owner != b.owner
}

fn find_doomed(n: &Node, to: &HashMap<&str, (Option<&str>, &Node)>, out: &mut Vec<String>) {
    for c in &n.children {
        let keep = matches!(to.get(c.id.as_str()), Some((Some(p), t)) if *p == n.id && !needs_replace(c, t));
        if keep {
            find_doomed(c, to, out);
        } else {
            out.push(c.id.clone());
        }
    }
}

fn sync(work: &mut Node, to: &Node, ops: &mut Vec<TreeOp>) {
    let fields = changed_fields(work, to);
    if fields != NodeFields::default() {
        let op = TreeOp::Change {
            id: to.id.clone(),
            fields,
        };
        if apply_one(work, &op).is_ok() {
            ops.push(op);
        }
    }
    for (i, c) in to.children.iter().enumerate() {
        match work.children.iter().position(|w| w.id == c.id) {
            Some(j) if j == i => sync(&mut work.children[i], c, ops),
            found => {
                if found.is_some() {
                    // A reorder among siblings: move it by removing and
                    // adding it back where it belongs.
                    work.children.retain(|w| w.id != c.id);
                    ops.push(TreeOp::Remove { id: c.id.clone() });
                }
                let at = i.min(work.children.len());
                work.children.insert(at, c.clone());
                ops.push(TreeOp::Add {
                    parent: to.id.clone(),
                    index: i as u64,
                    node: c.clone(),
                });
            }
        }
    }
}

fn changed_fields(a: &Node, b: &Node) -> NodeFields {
    fn differ<T: PartialEq + Clone>(a: &T, b: &T) -> Option<T> {
        (a != b).then(|| b.clone())
    }
    NodeFields {
        role: differ(&a.role, &b.role),
        name: differ(&a.name, &b.name),
        value: if a.value != b.value {
            b.value.clone()
        } else {
            None
        },
        states: differ(&a.states, &b.states),
        actions: differ(&a.actions, &b.actions),
        bounds: differ(&a.bounds, &b.bounds),
    }
}

/// The body of a tree event, once any blob reference is resolved.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct TreeBody {
    root: Option<Node>,
    version: Option<u64>,
    diff: Option<TreeDiff>,
}

/// Replays tree events, in order, into the tree they describe.
#[derive(Debug, Default)]
pub(crate) struct Replay {
    pub(crate) tree: Option<Tree>,
}

impl Replay {
    /// Takes one event. `resolve` turns a blob reference into its bytes.
    pub(crate) fn feed(
        &mut self,
        event: &Event,
        resolve: &dyn Fn(&Hash) -> ToolResult<Vec<u8>>,
    ) -> ToolResult<()> {
        if event.stream != Stream::Tree {
            return Ok(());
        }
        let seq = event.seq;
        let err = |msg: String| ToolError::Internal(format!("tree event {seq}: {msg}"));
        let body = match event.body.get("blob").and_then(Value::as_str) {
            Some(h) => {
                let bytes = resolve(&Hash(h.to_string()))?;
                serde_json::from_slice(&bytes)
                    .map_err(|e| err(format!("blob is not a tree body: {e}")))?
            }
            None => serde_json::from_value::<TreeBody>(event.body.clone())
                .map_err(|e| err(format!("{e}")))?,
        };
        match body {
            TreeBody {
                root: Some(root),
                version: Some(version),
                diff: None,
            } => {
                if let Some(id) = duplicate_id(&root) {
                    return Err(err(format!("snapshot repeats node id {id}")));
                }
                self.tree = Some(Tree { version, root });
            }
            TreeBody {
                root: None,
                version: None,
                diff: Some(d),
            } => {
                let tree = self
                    .tree
                    .as_mut()
                    .ok_or_else(|| err("a diff before any snapshot".into()))?;
                if d.from_version != tree.version {
                    return Err(err(format!(
                        "diff from version {} but the tree is at {}",
                        d.from_version, tree.version
                    )));
                }
                apply(&mut tree.root, &d.ops).map_err(|e| err(e.to_string()))?;
                tree.version = d.to_version;
            }
            _ => {
                return Err(err(
                    "a tree body is {\"root\", \"version\"} or {\"diff\"}".into()
                ))
            }
        }
        Ok(())
    }
}
