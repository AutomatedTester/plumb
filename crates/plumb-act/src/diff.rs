//! The tree diff an action replies with: what changed, by node id.

use plumb_protocol::protocol::{Node, TreeDiff};

/// The operations that turn `from` into `to`. A removed or added subtree is
/// reported once, at its root. A node that moved to another parent is a
/// remove and an add.
pub fn diff(from_version: u64, _from: &Node, to_version: u64, _to: &Node) -> TreeDiff {
    TreeDiff {
        from_version,
        to_version,
        ops: vec![],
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
}
