//! The daemon-side tree store: holds the latest tree and its version, and
//! applies the probe's diffs in order.

mod common;

use common::*;
use plumb_protocol::protocol::{Node, NodeFields, TreeDiff, TreeOp};
use plumb_semantic::TreeStore;

fn store_of(version: u64, root: Node) -> TreeStore {
    TreeStore::new(version, root).expect("a tree with unique ids")
}

fn page() -> Node {
    node(
        "n0",
        "document",
        "Shop",
        vec![
            node("n1", "list", "", vec![leaf("a", "listitem", "Socks")]),
            leaf("n2", "button", "Checkout"),
        ],
    )
}

fn diff(from: u64, to: u64, ops: Vec<TreeOp>) -> TreeDiff {
    TreeDiff {
        from_version: from,
        to_version: to,
        ops,
    }
}

#[test]
fn a_new_store_holds_the_snapshot_it_was_given() {
    let store = store_of(3, page());
    assert_eq!(store.version(), 3);
    assert_eq!(store.root(), &page());
}

#[test]
fn add_inserts_a_subtree_at_the_index() {
    let mut store = store_of(1, page());
    store
        .apply(&diff(
            1,
            2,
            vec![TreeOp::Add {
                parent: "n1".into(),
                index: 0,
                node: leaf("b", "listitem", "Shoes"),
            }],
        ))
        .unwrap();
    assert_eq!(store.version(), 2);
    let list = &store.root().children[0];
    let names: Vec<_> = list.children.iter().map(|n| n.name.as_str()).collect();
    assert_eq!(names, ["Shoes", "Socks"]);
}

#[test]
fn add_at_the_end_appends() {
    let mut store = store_of(1, page());
    store
        .apply(&diff(
            1,
            2,
            vec![TreeOp::Add {
                parent: "n0".into(),
                index: 2,
                node: leaf("n3", "heading", "Done"),
            }],
        ))
        .unwrap();
    assert_eq!(store.root().children[2].id, "n3");
}

#[test]
fn remove_drops_the_node_and_its_subtree() {
    let mut store = store_of(1, page());
    store
        .apply(&diff(1, 2, vec![TreeOp::Remove { id: "n1".into() }]))
        .unwrap();
    assert_eq!(store.root().children.len(), 1);
    assert!(
        store.find("a").is_none(),
        "descendants go with their parent"
    );
}

#[test]
fn change_updates_only_the_given_fields() {
    let mut store = store_of(1, page());
    store
        .apply(&diff(
            1,
            2,
            vec![TreeOp::Change {
                id: "n2".into(),
                fields: NodeFields {
                    name: Some("Pay now".into()),
                    states: Some(vec!["disabled".into()]),
                    ..NodeFields::default()
                },
            }],
        ))
        .unwrap();
    let n2 = store.find("n2").unwrap();
    assert_eq!(n2.name, "Pay now");
    assert_eq!(n2.states, ["disabled"]);
    assert_eq!(n2.role, "button", "unchanged fields stay");
}

#[test]
fn ops_apply_in_order() {
    let mut store = store_of(1, page());
    store
        .apply(&diff(
            1,
            2,
            vec![
                TreeOp::Add {
                    parent: "n1".into(),
                    index: 1,
                    node: leaf("b", "listitem", "Shoes"),
                },
                TreeOp::Change {
                    id: "b".into(),
                    fields: NodeFields {
                        name: Some("Boots".into()),
                        ..NodeFields::default()
                    },
                },
            ],
        ))
        .unwrap();
    assert_eq!(store.find("b").unwrap().name, "Boots");
}

#[test]
fn a_diff_from_another_version_is_rejected_and_changes_nothing() {
    let mut store = store_of(5, page());
    let err = store.apply(&diff(4, 6, vec![TreeOp::Remove { id: "n2".into() }]));
    assert!(err.is_err());
    assert_eq!(store.version(), 5);
    assert_eq!(store.root(), &page());
}

#[test]
fn a_diff_must_move_the_version_forward() {
    let mut store = store_of(5, page());
    assert!(store.apply(&diff(5, 5, vec![])).is_err());
    assert!(store.apply(&diff(5, 4, vec![])).is_err());
}

#[test]
fn a_bad_op_rejects_the_whole_diff() {
    let mut store = store_of(1, page());
    let bad = diff(
        1,
        2,
        vec![
            TreeOp::Remove { id: "n2".into() },
            TreeOp::Remove { id: "ghost".into() },
        ],
    );
    assert!(store.apply(&bad).is_err());
    assert_eq!(store.root(), &page(), "the first op is rolled back");
    assert_eq!(store.version(), 1);
}

#[test]
fn bad_ops_are_errors() {
    let cases = vec![
        TreeOp::Remove { id: "n0".into() },
        TreeOp::Remove { id: "ghost".into() },
        TreeOp::Change {
            id: "ghost".into(),
            fields: NodeFields::default(),
        },
        TreeOp::Add {
            parent: "ghost".into(),
            index: 0,
            node: leaf("x", "button", "X"),
        },
        TreeOp::Add {
            parent: "n0".into(),
            index: 3,
            node: leaf("x", "button", "X"),
        },
        TreeOp::Add {
            parent: "n0".into(),
            index: 0,
            node: leaf("a", "button", "duplicate id"),
        },
    ];
    for op in cases {
        let mut store = store_of(1, page());
        assert!(
            store.apply(&diff(1, 2, vec![op.clone()])).is_err(),
            "{op:?} should be rejected"
        );
    }
}

#[test]
fn replace_swaps_in_a_new_snapshot() {
    let mut store = store_of(1, page());
    store.replace(9, leaf("n0", "document", "Fresh")).unwrap();
    assert_eq!(store.version(), 9);
    assert_eq!(store.root().name, "Fresh");
}

#[test]
fn find_reaches_any_depth() {
    let store = store_of(1, page());
    assert_eq!(store.find("a").unwrap().name, "Socks");
    assert_eq!(store.find("n0").unwrap().role, "document");
}

#[test]
fn a_tree_with_repeated_ids_is_rejected() {
    let twins = node(
        "n0",
        "document",
        "",
        vec![leaf("x", "button", "A"), leaf("x", "button", "B")],
    );
    assert!(TreeStore::new(1, twins.clone()).is_err());
    let mut store = store_of(1, page());
    assert!(store.replace(2, twins).is_err());
    assert_eq!(store.version(), 1, "a rejected snapshot changes nothing");
    assert_eq!(store.root(), &page());
}

#[test]
fn a_navigation_root_diff_restarts_the_version() {
    // A new page's probe numbers its versions from 1 again, so the diff
    // that carries its root can go backwards; the store follows it.
    let mut store = store_of(7, page());
    let next = node("n0", "document", "Home", vec![leaf("n1", "link", "Shop")]);
    store
        .apply(&diff(7, 1, vec![TreeOp::Root { node: next.clone() }]))
        .unwrap();
    assert_eq!(store.version(), 1);
    assert_eq!(store.root(), &next);
    // Diffs from the new page's versions then apply as usual.
    store
        .apply(&diff(1, 2, vec![TreeOp::Remove { id: "n1".into() }]))
        .unwrap();
    assert_eq!(store.version(), 2);
}

#[test]
fn only_a_lone_root_op_may_restart_the_version() {
    let mut store = store_of(7, page());
    let backwards = diff(7, 1, vec![TreeOp::Remove { id: "n2".into() }]);
    assert!(store.apply(&backwards).is_err());
    let stale = diff(6, 1, vec![TreeOp::Root { node: page() }]);
    assert!(store.apply(&stale).is_err());
    let zero = diff(7, 0, vec![TreeOp::Root { node: page() }]);
    assert!(store.apply(&zero).is_err());
    assert_eq!(store.version(), 7);
    assert_eq!(store.root(), &page());
}

#[test]
fn navigating_from_an_unchanged_page_keeps_version_one() {
    let mut store = store_of(1, page());
    let next = node("n0", "document", "Home", vec![]);
    store
        .apply(&diff(1, 1, vec![TreeOp::Root { node: next.clone() }]))
        .unwrap();
    assert_eq!((store.version(), store.root()), (1, &next));
}

#[test]
fn a_root_op_must_be_alone_in_its_diff() {
    let mut store = store_of(1, page());
    let mixed = diff(
        1,
        2,
        vec![
            TreeOp::Root { node: page() },
            TreeOp::Remove { id: "n2".into() },
        ],
    );
    assert!(store.apply(&mixed).is_err());
    assert_eq!((store.version(), store.root()), (1, &page()));
}
