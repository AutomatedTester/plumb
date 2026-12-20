//! The tree diff an action replies with: what changed, by node id.

use std::collections::{HashMap, HashSet};

use plumb_protocol::protocol::{Node, NodeFields, TreeDiff, TreeOp};

/// Where a node sits: its parent's id (none for the root) and the node.
type Index<'a> = HashMap<&'a str, (Option<&'a str>, &'a Node)>;

fn index<'a>(n: &'a Node, parent: Option<&'a str>, out: &mut Index<'a>, order: &mut Vec<&'a str>) {
    out.insert(&n.id, (parent, n));
    order.push(&n.id);
    for c in &n.children {
        index(c, Some(&n.id), out, order);
    }
}

/// The operations that turn `from` into `to`. A new root id (a navigation)
/// is a single root op carrying `to`. Otherwise a removed or added subtree is
/// reported once, at its root. A node that moved to another parent is a
/// remove and an add, and so is a node whose siblings were reordered
/// around it. Removes come first, then adds, then changes, each in
/// document order.
pub fn diff(from_version: u64, from: &Node, to_version: u64, to: &Node) -> TreeDiff {
    if from.id != to.id {
        // A new root, as after a navigation: the whole new tree, alone.
        return TreeDiff {
            from_version,
            to_version,
            ops: vec![TreeOp::Root { node: to.clone() }],
        };
    }
    let (mut before, mut before_order) = (Index::new(), Vec::new());
    let (mut after, mut after_order) = (Index::new(), Vec::new());
    index(from, None, &mut before, &mut before_order);
    index(to, None, &mut after, &mut after_order);

    let same_parent = |id: &str| match (before.get(id), after.get(id)) {
        (Some((p1, _)), Some((p2, _))) => p1 == p2,
        _ => false,
    };
    // Siblings that kept their parent but not their order: the longest run
    // that kept its order stays, the rest move (a remove and an add).
    let mut moved = HashSet::new();
    for &id in &before_order {
        let (Some((_, old)), Some((_, new))) = (before.get(id), after.get(id)) else {
            continue;
        };
        let kept = |n: &&Node| same_parent(&n.id);
        let old: Vec<&str> = old
            .children
            .iter()
            .filter(kept)
            .map(|c| c.id.as_str())
            .collect();
        let new: Vec<&str> = new
            .children
            .iter()
            .filter(kept)
            .map(|c| c.id.as_str())
            .collect();
        let stay = longest_common_subsequence(&old, &new);
        moved.extend(old.into_iter().filter(|id| !stay.contains(id)));
    }
    // A node survives if it is in both trees under the same parent, in the
    // same order among its surviving siblings.
    let survives = |id: &str| same_parent(id) && !moved.contains(id);
    // Only the root of a gone or new subtree is reported.
    let reported_root = |id: &str, tree: &Index| match tree[id].0 {
        Some(parent) => survives(parent),
        None => true,
    };

    let mut ops = Vec::new();
    for &id in &before_order {
        if !survives(id) && reported_root(id, &before) {
            ops.push(TreeOp::Remove { id: id.to_owned() });
        }
    }
    for &id in &after_order {
        if !survives(id) && reported_root(id, &after) {
            let (parent, node) = after[id];
            let Some(parent) = parent else {
                // The root kept its id, so it survives and never gets here.
                continue;
            };
            let index = after[parent].1.children.iter().position(|c| c.id == id);
            ops.push(TreeOp::Add {
                parent: parent.to_owned(),
                index: index.unwrap_or_default() as u64,
                node: node.clone(),
            });
        }
    }
    for &id in &after_order {
        if survives(id) {
            let fields = changed(before[id].1, after[id].1);
            if fields != NodeFields::default() {
                ops.push(TreeOp::Change {
                    id: id.to_owned(),
                    fields,
                });
            }
        }
    }
    TreeDiff {
        from_version,
        to_version,
        ops,
    }
}

/// The longest run of ids that appears in the same order in both lists.
fn longest_common_subsequence<'a>(a: &[&'a str], b: &[&'a str]) -> HashSet<&'a str> {
    let mut len = vec![vec![0usize; b.len() + 1]; a.len() + 1];
    for i in (0..a.len()).rev() {
        for j in (0..b.len()).rev() {
            len[i][j] = if a[i] == b[j] {
                len[i + 1][j + 1] + 1
            } else {
                len[i + 1][j].max(len[i][j + 1])
            };
        }
    }
    let (mut i, mut j, mut out) = (0, 0, HashSet::new());
    while i < a.len() && j < b.len() {
        if a[i] == b[j] {
            out.insert(a[i]);
            i += 1;
            j += 1;
        } else if len[i + 1][j] >= len[i][j + 1] {
            i += 1;
        } else {
            j += 1;
        }
    }
    out
}

fn changed(a: &Node, b: &Node) -> NodeFields {
    fn field<T: PartialEq + Clone>(a: &T, b: &T) -> Option<T> {
        (a != b).then(|| b.clone())
    }
    NodeFields {
        role: field(&a.role, &b.role),
        name: field(&a.name, &b.name),
        // A value that went away is reported as an empty one.
        value: (a.value != b.value).then(|| b.value.clone().unwrap_or_default()),
        states: field(&a.states, &b.states),
        actions: field(&a.actions, &b.actions),
        bounds: field(&a.bounds, &b.bounds),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::{node, page};
    use plumb_protocol::protocol::{NodeFields, TreeOp};

    fn button(id: &str, name: &str) -> Node {
        node(id, "button", name, (10.0, 10.0, 80.0, 30.0))
    }

    #[test]
    fn the_same_tree_has_no_ops() {
        let t = page(vec![button("b1", "Pay")]);
        let d = diff(4, &t, 5, &t);
        assert_eq!((d.from_version, d.to_version), (4, 5));
        assert!(d.ops.is_empty());
    }

    #[test]
    fn a_replaced_root_is_one_root_op_carrying_the_new_tree() {
        let before = page(vec![button("b1", "Pay")]);
        let mut after = node("p2", "document", "Receipt", (0.0, 0.0, 800.0, 600.0));
        after.children = vec![node("h1", "heading", "Thank you", (0.0, 0.0, 200.0, 24.0))];
        let d = diff(1, &before, 2, &after);
        assert_eq!(
            d.ops,
            vec![TreeOp::Root {
                node: after.clone()
            }]
        );
        assert_eq!(apply(&before, &d), after);
    }

    #[test]
    fn a_removed_subtree_is_one_remove_at_its_root() {
        let mut dialog = node("d1", "dialog", "Payment", (0.0, 0.0, 400.0, 300.0));
        dialog.children = vec![button("b1", "Pay")];
        let d = diff(1, &page(vec![dialog]), 2, &page(vec![]));
        assert_eq!(d.ops, vec![TreeOp::Remove { id: "d1".into() }]);
    }

    #[test]
    fn an_added_node_names_its_parent_and_index() {
        let alert = node("a1", "alert", "Paid", (0.0, 0.0, 100.0, 20.0));
        let d = diff(
            1,
            &page(vec![button("b1", "Pay")]),
            2,
            &page(vec![button("b1", "Pay"), alert.clone()]),
        );
        assert_eq!(
            d.ops,
            vec![TreeOp::Add {
                parent: "root".into(),
                index: 1,
                node: alert
            }]
        );
    }

    #[test]
    fn a_change_carries_only_the_fields_that_changed() {
        let mut after = button("b1", "Paying");
        after.states = vec!["disabled".into()];
        let d = diff(1, &page(vec![button("b1", "Pay")]), 2, &page(vec![after]));
        assert_eq!(
            d.ops,
            vec![TreeOp::Change {
                id: "b1".into(),
                fields: NodeFields {
                    name: Some("Paying".into()),
                    states: Some(vec!["disabled".into()]),
                    ..NodeFields::default()
                }
            }]
        );
    }

    #[test]
    fn a_node_that_moved_parent_is_removed_and_added() {
        let mut list = node("l1", "list", "", (0.0, 0.0, 100.0, 100.0));
        let b = button("b1", "Pay");
        let before = page(vec![list.clone(), b.clone()]);
        list.children = vec![b.clone()];
        let after = page(vec![list]);
        let d = diff(1, &before, 2, &after);
        assert_eq!(
            d.ops,
            vec![
                TreeOp::Remove { id: "b1".into() },
                TreeOp::Add {
                    parent: "l1".into(),
                    index: 0,
                    node: b
                }
            ]
        );
    }

    /// Applies a diff the way a reader of the timeline would.
    fn apply(tree: &Node, d: &TreeDiff) -> Node {
        fn remove(n: &mut Node, id: &str) {
            n.children.retain(|c| c.id != id);
            n.children.iter_mut().for_each(|c| remove(c, id));
        }
        fn find_mut<'a>(n: &'a mut Node, id: &str) -> Option<&'a mut Node> {
            if n.id == id {
                return Some(n);
            }
            n.children.iter_mut().find_map(|c| find_mut(c, id))
        }
        let mut t = tree.clone();
        for op in &d.ops {
            match op {
                TreeOp::Remove { id } => remove(&mut t, id),
                TreeOp::Root { node } => t = node.clone(),
                TreeOp::Add {
                    parent,
                    index,
                    node,
                } => {
                    let p = find_mut(&mut t, parent).expect("parent exists");
                    p.children.insert(*index as usize, node.clone());
                }
                TreeOp::Change { id, fields } => {
                    let n = find_mut(&mut t, id).expect("node exists");
                    if let Some(v) = &fields.name {
                        n.name = v.clone();
                    }
                    if let Some(v) = &fields.states {
                        n.states = v.clone();
                    }
                }
            }
        }
        t
    }

    fn ids(n: &Node) -> Vec<&str> {
        n.children.iter().map(|c| c.id.as_str()).collect()
    }

    #[test]
    fn reordered_siblings_are_reported_and_the_diff_applies() {
        let a = button("a", "A");
        let b = button("b", "B");
        let c = button("c", "C");
        let x = button("x", "X");
        let cases = [
            (
                vec![a.clone(), b.clone(), c.clone()],
                vec![c.clone(), b.clone(), a.clone()],
            ),
            (
                vec![a.clone(), b.clone()],
                vec![x.clone(), b.clone(), a.clone()],
            ),
            (
                vec![a.clone(), b.clone(), c.clone()],
                vec![b.clone(), x.clone(), c.clone()],
            ),
        ];
        for (before, after) in cases {
            let (from, to) = (page(before), page(after));
            let d = diff(1, &from, 2, &to);
            assert!(!d.ops.is_empty());
            assert_eq!(ids(&apply(&from, &d)), ids(&to), "{:?}", d.ops);
        }
    }
}
