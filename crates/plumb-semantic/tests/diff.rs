//! Diffing two trees into ops the store can apply. Used for the diff an
//! action reports and for the cross-check against the engine's own tree.

mod common;

use common::*;
use plumb_protocol::protocol::{Bounds, Node, NodeFields, TreeOp};
use plumb_semantic::{diff_trees, TreeStore};

fn page() -> Node {
    node(
        "n0",
        "document",
        "Shop",
        vec![
            node(
                "n1",
                "list",
                "",
                vec![
                    leaf("a", "listitem", "Socks"),
                    leaf("b", "listitem", "Shoes"),
                ],
            ),
            leaf("n2", "button", "Checkout"),
        ],
    )
}

/// Applying the diff of (old, new) to old must give new.
fn round_trips(old: Node, new: Node) -> Vec<TreeOp> {
    let d = diff_trees(1, 2, &old, &new).expect("trees with the same root diff");
    assert_eq!((d.from_version, d.to_version), (1, 2));
    let mut store = TreeStore::new(1, old).unwrap();
    store.apply(&d).expect("a computed diff applies cleanly");
    assert_eq!(store.root(), &new);
    d.ops
}

#[test]
fn equal_trees_have_no_ops() {
    assert!(round_trips(page(), page()).is_empty());
}

#[test]
fn a_changed_name_is_one_change_op() {
    let mut new = page();
    new.children[1].name = "Pay".into();
    assert_eq!(
        round_trips(page(), new),
        vec![TreeOp::Change {
            id: "n2".into(),
            fields: NodeFields {
                name: Some("Pay".into()),
                ..NodeFields::default()
            },
        }]
    );
}

#[test]
fn several_changed_fields_go_in_one_op() {
    let mut new = page();
    let n2 = &mut new.children[1];
    n2.states = vec!["disabled".into()];
    n2.actions = vec![];
    n2.value = Some("x".into());
    n2.bounds = Bounds {
        x: 5.0,
        y: 5.0,
        width: 1.0,
        height: 1.0,
    };
    let ops = round_trips(page(), new);
    assert_eq!(ops.len(), 1);
}

#[test]
fn a_new_node_is_one_add_op() {
    let mut new = page();
    new.children[0]
        .children
        .insert(1, leaf("c", "listitem", "Hats"));
    assert_eq!(
        round_trips(page(), new),
        vec![TreeOp::Add {
            parent: "n1".into(),
            index: 1,
            node: leaf("c", "listitem", "Hats"),
        }]
    );
}

#[test]
fn a_new_subtree_is_one_add_op() {
    let mut new = page();
    new.children.push(node(
        "d",
        "dialog",
        "Sure?",
        vec![leaf("d1", "button", "Yes"), leaf("d2", "button", "No")],
    ));
    let ops = round_trips(page(), new);
    assert_eq!(ops.len(), 1, "children ride along with their parent");
}

#[test]
fn a_removed_subtree_is_one_remove_op() {
    let mut new = page();
    new.children.remove(0);
    assert_eq!(
        round_trips(page(), new),
        vec![TreeOp::Remove { id: "n1".into() }]
    );
}

#[test]
fn reordered_siblings_round_trip() {
    let mut new = page();
    new.children[0].children.reverse();
    round_trips(page(), new);
}

#[test]
fn a_node_moved_to_a_new_parent_round_trips() {
    let mut new = page();
    let socks = new.children[0].children.remove(0);
    new.children.push(socks);
    round_trips(page(), new);
}

#[test]
fn a_cleared_value_round_trips() {
    let mut old = page();
    old.children[1].value = Some("x".into());
    round_trips(old, page());
}

#[test]
fn a_changed_owner_round_trips() {
    let mut new = page();
    new.children[1].owner = Some(plumb_protocol::protocol::Owner::Page);
    round_trips(page(), new);
}

#[test]
fn a_mix_of_everything_round_trips() {
    let old = page();
    let new = node(
        "n0",
        "document",
        "Shop (2)",
        vec![
            leaf("n2", "button", "Checkout"),
            node(
                "n1",
                "list",
                "Basket",
                vec![
                    leaf("b", "listitem", "Shoes"),
                    leaf("c", "listitem", "Hats"),
                    node(
                        "a",
                        "listitem",
                        "Socks",
                        vec![leaf("a1", "button", "Delete")],
                    ),
                ],
            ),
        ],
    );
    round_trips(old, new);
}

#[test]
fn different_roots_cannot_be_diffed() {
    assert!(diff_trees(1, 2, &page(), &leaf("other", "document", "")).is_err());
}

#[test]
fn moving_one_item_in_a_long_list_moves_only_that_item() {
    let items: Vec<Node> = (0..20)
        .map(|i| leaf(&format!("i{i}"), "listitem", &format!("Item {i}")))
        .collect();
    let old = node("n0", "list", "", items.clone());
    let mut moved = items;
    let last = moved.pop().unwrap();
    moved.insert(0, last);
    let ops = round_trips(old, node("n0", "list", "", moved));
    assert_eq!(
        ops,
        vec![
            TreeOp::Remove { id: "i19".into() },
            TreeOp::Add {
                parent: "n0".into(),
                index: 0,
                node: leaf("i19", "listitem", "Item 19"),
            },
        ]
    );
}

#[test]
fn trees_with_repeated_ids_cannot_be_diffed() {
    let twins = node(
        "n0",
        "document",
        "",
        vec![leaf("x", "button", "A"), leaf("x", "button", "B")],
    );
    assert!(diff_trees(1, 2, &page(), &twins).is_err());
    assert!(diff_trees(1, 2, &twins, &page()).is_err());
}
