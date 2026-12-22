//! Tree at any event, checked against a reference that replays the same
//! changes independently of the store.

mod common;

use common::{stepped, store};
use plumb_protocol::{
    protocol::{Bounds, Node, NodeFields, TreeDiff, TreeOp},
    timeline::Stream,
    tool::ToolError,
};
use plumb_timeline::{TimelineWriter, Tree, TreeChanges};
use serde_json::json;

/// A small deterministic generator, so failures reproduce.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
    fn chance(&mut self, percent: u64) -> bool {
        self.next() % 100 < percent
    }
}

fn node(id: &str, role: &str) -> Node {
    Node {
        id: id.into(),
        role: role.into(),
        name: format!("{role} {id}"),
        value: None,
        states: vec![],
        actions: vec![],
        bounds: Bounds {
            x: 0.0,
            y: 0.0,
            width: 10.0,
            height: 10.0,
        },
        owner: None,
        children: vec![],
    }
}

// The reference: a deliberately naive tree, kept as a flat list of
// (id, parent) plus per-id node fields, rebuilt into a Node on demand.

#[derive(Clone)]
struct Reference {
    /// (id, parent id, fields with no children), in sibling order.
    nodes: Vec<(String, Option<String>, Node)>,
}

impl Reference {
    fn from_root(root: &Node) -> Self {
        let mut r = Reference { nodes: vec![] };
        r.insert_subtree(root, None, 0);
        r
    }

    fn insert_subtree(&mut self, n: &Node, parent: Option<&str>, index: usize) {
        // Position in the flat list among siblings: after the index-th sibling.
        let siblings: Vec<usize> = (0..self.nodes.len())
            .filter(|&i| self.nodes[i].1.as_deref() == parent)
            .collect();
        let at = if index < siblings.len() {
            siblings[index]
        } else {
            self.nodes.len()
        };
        let mut flat = n.clone();
        flat.children.clear();
        self.nodes
            .insert(at, (n.id.clone(), parent.map(String::from), flat));
        for (i, c) in n.children.iter().enumerate() {
            self.insert_subtree(c, Some(&n.id), i);
        }
    }

    fn remove(&mut self, id: &str) {
        let kids: Vec<String> = self
            .nodes
            .iter()
            .filter(|n| n.1.as_deref() == Some(id))
            .map(|n| n.0.clone())
            .collect();
        for k in kids {
            self.remove(&k);
        }
        self.nodes.retain(|n| n.0 != id);
    }

    fn get(&mut self, id: &str) -> &mut Node {
        &mut self.nodes.iter_mut().find(|n| n.0 == id).unwrap().2
    }

    fn apply(&mut self, op: &TreeOp) {
        match op {
            TreeOp::Add {
                parent,
                index,
                node,
            } => self.insert_subtree(node, Some(parent), *index as usize),
            TreeOp::Remove { id } => self.remove(id),
            TreeOp::Root { node } => *self = Reference::from_root(node),
            TreeOp::Change { id, fields } => {
                let n = self.get(id);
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
    }

    fn build(&self, id: &str) -> Node {
        let mut n = self.nodes.iter().find(|n| n.0 == id).unwrap().2.clone();
        n.children = self
            .nodes
            .iter()
            .filter(|c| c.1.as_deref() == Some(id))
            .map(|c| self.build(&c.0))
            .collect();
        n
    }

    fn root(&self) -> Node {
        let root = self.nodes.iter().find(|n| n.1.is_none()).unwrap();
        self.build(&root.0)
    }

    fn ids(&self) -> Vec<String> {
        self.nodes.iter().map(|n| n.0.clone()).collect()
    }

    fn children(&self, id: &str) -> usize {
        self.nodes
            .iter()
            .filter(|n| n.1.as_deref() == Some(id))
            .count()
    }
}

const ROLES: [&str; 5] = ["button", "list", "listitem", "dialog", "textbox"];

fn random_ops(rng: &mut Rng, r: &mut Reference, next_id: &mut u64) -> Vec<TreeOp> {
    let mut ops = vec![];
    for _ in 0..1 + rng.below(4) {
        let ids = r.ids();
        let root = r.root().id;
        let op = match rng.below(3) {
            0 => {
                let parent = ids[rng.below(ids.len())].clone();
                let index = rng.below(r.children(&parent) + 1) as u64;
                let mut n = node(&format!("n{next_id}"), ROLES[rng.below(ROLES.len())]);
                *next_id += 1;
                if rng.chance(30) {
                    n.children.push(node(&format!("n{next_id}"), "text"));
                    *next_id += 1;
                }
                TreeOp::Add {
                    parent,
                    index,
                    node: n,
                }
            }
            1 if ids.len() > 1 => {
                let candidates: Vec<_> = ids.into_iter().filter(|i| *i != root).collect();
                TreeOp::Remove {
                    id: candidates[rng.below(candidates.len())].clone(),
                }
            }
            _ => {
                let id = ids[rng.below(ids.len())].clone();
                let mut fields = NodeFields::default();
                if rng.chance(50) {
                    fields.name = Some(format!("renamed {}", rng.next() % 1000));
                }
                if rng.chance(30) {
                    fields.value = Some(format!("v{}", rng.next() % 100));
                }
                if rng.chance(30) {
                    fields.states = Some(vec!["focused".into()]);
                }
                if rng.chance(20) {
                    fields.bounds = Some(Bounds {
                        x: (rng.next() % 500) as f64,
                        y: 1.5,
                        width: 3.0,
                        height: 4.0,
                    });
                }
                TreeOp::Change { id, fields }
            }
        };
        r.apply(&op);
        ops.push(op);
    }
    ops
}

#[test]
fn tree_at_every_event_matches_a_replayed_reference() {
    let (_d, store) = store();
    let w = store.create_run("r1", stepped()).unwrap();
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    let mut next_id = 1;
    let mut version = 0;

    // expected[seq] is the reference tree once event seq has happened.
    let mut expected: Vec<Option<Tree>> = vec![];
    let mut reference: Option<Reference> = None;
    let snapshot = |w: &dyn TimelineWriter, root: &Node, version: u64, as_blob: bool| {
        let body = json!({"root": root, "version": version});
        if as_blob {
            let h = w.put_blob(&serde_json::to_vec(&body).unwrap()).unwrap();
            w.append(
                Stream::Tree,
                None,
                json!({"blob": h.0, "media_type": "application/json"}),
            )
        } else {
            w.append(Stream::Tree, None, body)
        }
        .unwrap()
    };

    // Events before any tree exist have no tree.
    w.append(Stream::Action, Some("a0"), json!({"intent": "open"}))
        .unwrap();
    expected.push(None);

    for step in 0..400 {
        let roll = rng.below(100);
        match reference.as_mut() {
            Some(r) if (3..6).contains(&roll) => {
                // A resync: the same tree sent whole again.
                version += 1;
                snapshot(&w, &r.root(), version, false);
            }
            Some(r) if (6..70).contains(&roll) => {
                let ops = random_ops(&mut rng, r, &mut next_id);
                let d = TreeDiff {
                    from_version: version,
                    to_version: version + 1,
                    ops,
                };
                version += 1;
                let body = json!({"diff": d});
                let body = if rng.chance(20) {
                    let h = w.put_blob(&serde_json::to_vec(&body).unwrap()).unwrap();
                    json!({"blob": h.0, "media_type": "application/json"})
                } else {
                    body
                };
                w.append(Stream::Tree, Some("a1"), body).unwrap();
            }
            Some(_) if roll >= 70 => {
                // Other streams do not move the tree.
                w.append(Stream::Network, None, json!({"url": "/api"}))
                    .unwrap();
            }
            _ => {
                // A navigation: a fresh root with a different id.
                let mut root = node(&format!("root{step}"), "document");
                root.children.push(node(&format!("n{next_id}"), "main"));
                next_id += 1;
                version += 1;
                snapshot(&w, &root, version, rng.chance(50));
                reference = Some(Reference::from_root(&root));
            }
        }
        expected.push(reference.as_ref().map(|r| Tree {
            version,
            root: r.root(),
        }));
    }

    for (seq, want) in expected.iter().enumerate() {
        assert_eq!(
            store.tree_at("r1", seq as u64).unwrap(),
            *want,
            "tree at event {seq}"
        );
    }

    // Every third event's tree, read in one go.
    let some: Vec<u64> = (0..expected.len() as u64).step_by(3).collect();
    let want: Vec<_> = expected.iter().step_by(3).cloned().collect();
    assert_eq!(store.trees_at("r1", &some).unwrap(), want);
    assert_eq!(
        store.trees_at("r1", &[2, 2]).unwrap(),
        [expected[2].clone(), expected[2].clone()]
    );
    assert!(store.trees_at("r1", &[2, 1]).is_err(), "read forwards only");

    // What changed between two events, applied to the earlier tree by the
    // reference, gives the later tree.
    let n = expected.len();
    for _ in 0..300 {
        let a = rng.below(n);
        let b = a + rng.below(n - a);
        let changes = store.tree_changes("r1", a as u64, b as u64).unwrap();
        let want = expected[b].clone();
        match changes {
            TreeChanges::Diff(d) => {
                let from = expected[a].as_ref().expect("a diff needs an earlier tree");
                let to = want.expect("a diff needs a later tree");
                assert_eq!(d.from_version, from.version, "{a}..{b}");
                assert_eq!(d.to_version, to.version, "{a}..{b}");
                let mut r = Reference::from_root(&from.root);
                for op in &d.ops {
                    r.apply(op);
                }
                assert_eq!(r.root(), to.root, "changes {a}..{b}: {:?}", d.ops);
            }
            TreeChanges::Replaced(tree) => {
                let root_changed = match &expected[a] {
                    None => true,
                    Some(from) => from.root.id != tree.root.id,
                };
                assert!(root_changed, "{a}..{b} replaced though the root stayed");
                assert_eq!(Some(tree), want);
            }
        }
    }
}

#[test]
fn no_change_is_an_empty_diff() {
    let (_d, store) = store();
    let w = store.create_run("r1", stepped()).unwrap();
    let root = node("root", "document");
    w.append(Stream::Tree, None, json!({"root": root, "version": 3}))
        .unwrap();
    w.append(Stream::Log, None, json!({})).unwrap();
    assert_eq!(
        store.tree_changes("r1", 0, 1).unwrap(),
        TreeChanges::Diff(TreeDiff {
            from_version: 3,
            to_version: 3,
            ops: vec![]
        })
    );
}

#[test]
fn a_diff_that_skips_a_version_is_a_tool_error() {
    let (_d, store) = store();
    let w = store.create_run("r1", stepped()).unwrap();
    w.append(
        Stream::Tree,
        None,
        json!({"root": node("root", "document"), "version": 1}),
    )
    .unwrap();
    let d = TreeDiff {
        from_version: 2,
        to_version: 3,
        ops: vec![],
    };
    w.append(Stream::Tree, None, json!({"diff": d})).unwrap();
    assert!(store.tree_at("r1", 0).unwrap().is_some());
    assert!(matches!(
        store.tree_at("r1", 1),
        Err(ToolError::Internal(_))
    ));
}

#[test]
fn a_diff_before_any_snapshot_is_a_tool_error() {
    let (_d, store) = store();
    let w = store.create_run("r1", stepped()).unwrap();
    let d = TreeDiff {
        from_version: 0,
        to_version: 1,
        ops: vec![],
    };
    w.append(Stream::Tree, None, json!({"diff": d})).unwrap();
    assert!(matches!(
        store.tree_at("r1", 0),
        Err(ToolError::Internal(_))
    ));
}

#[test]
fn ops_on_missing_nodes_are_tool_errors() {
    let (_d, store) = store();
    let bad = [
        TreeOp::Remove { id: "ghost".into() },
        TreeOp::Remove { id: "root".into() },
        TreeOp::Change {
            id: "ghost".into(),
            fields: NodeFields::default(),
        },
        TreeOp::Add {
            parent: "ghost".into(),
            index: 0,
            node: node("x", "button"),
        },
        TreeOp::Add {
            parent: "root".into(),
            index: 5,
            node: node("x", "button"),
        },
        TreeOp::Add {
            parent: "root".into(),
            index: 0,
            node: node("root", "button"),
        },
    ];
    for (i, op) in bad.into_iter().enumerate() {
        let run = format!("r{i}");
        let w = store.create_run(&run, stepped()).unwrap();
        w.append(
            Stream::Tree,
            None,
            json!({"root": node("root", "document"), "version": 0}),
        )
        .unwrap();
        let d = TreeDiff {
            from_version: 0,
            to_version: 1,
            ops: vec![op.clone()],
        };
        w.append(Stream::Tree, None, json!({"diff": d})).unwrap();
        assert!(
            matches!(store.tree_at(&run, 1), Err(ToolError::Internal(_))),
            "{op:?}"
        );
    }
}

#[test]
fn tree_events_need_a_root_or_a_diff() {
    let (_d, store) = store();
    let w = store.create_run("r1", stepped()).unwrap();
    w.append(Stream::Tree, None, json!({"something": "else"}))
        .unwrap();
    assert!(matches!(
        store.tree_at("r1", 0),
        Err(ToolError::Internal(_))
    ));
}

#[test]
fn events_that_do_not_exist_have_no_tree() {
    let (_d, store) = store();
    let w = store.create_run("r1", stepped()).unwrap();
    w.append(Stream::Log, None, json!({})).unwrap();
    assert_eq!(store.tree_at("r1", 0).unwrap(), None);
    assert!(matches!(
        store.tree_at("r1", 1),
        Err(ToolError::Internal(_))
    ));
    assert!(matches!(
        store.tree_changes("r1", 0, 1),
        Err(ToolError::Internal(_))
    ));
    assert!(matches!(
        store.tree_at("nope", 0),
        Err(ToolError::Internal(_))
    ));
}

#[test]
fn changes_run_forwards() {
    let (_d, store) = store();
    let w = store.create_run("r1", stepped()).unwrap();
    w.append(Stream::Log, None, json!({})).unwrap();
    w.append(Stream::Log, None, json!({})).unwrap();
    assert!(matches!(
        store.tree_changes("r1", 1, 0),
        Err(ToolError::Internal(_))
    ));
}

#[test]
fn diffs_cover_moves_reorders_and_cleared_values() {
    let tree = |root: Node, version| Tree { version, root };
    let with = |mut n: Node, kids: Vec<Node>| {
        n.children = kids;
        n
    };
    let mut valued = node("c", "textbox");
    valued.value = Some("typed".into());

    // root[a[x], b, c=typed]  ->  root[c, b[x], a]
    let from = tree(
        with(
            node("root", "document"),
            vec![
                with(node("a", "list"), vec![node("x", "listitem")]),
                node("b", "list"),
                valued,
            ],
        ),
        1,
    );
    let to = tree(
        with(
            node("root", "document"),
            vec![
                node("c", "textbox"),
                with(node("b", "list"), vec![node("x", "listitem")]),
                node("a", "list"),
            ],
        ),
        2,
    );
    let d = plumb_timeline::tree::diff(&from, &to).expect("same root");
    assert_eq!((d.from_version, d.to_version), (1, 2));
    let mut root = from.root.clone();
    plumb_timeline::tree::apply(&mut root, &d.ops).unwrap();
    assert_eq!(root, to.root);
    // And the reference agrees.
    let mut r = Reference::from_root(&from.root);
    for op in &d.ops {
        r.apply(op);
    }
    assert_eq!(r.root(), to.root);

    let other_root = tree(node("elsewhere", "document"), 3);
    assert_eq!(plumb_timeline::tree::diff(&from, &other_root), None);
}

#[test]
fn duplicate_ids_are_tool_errors_not_crashes() {
    let with = |mut n: Node, kids: Vec<Node>| {
        n.children = kids;
        n
    };
    let dup = with(
        node("root", "document"),
        vec![node("x", "button"), node("x", "button")],
    );

    // A snapshot with a repeated id is refused.
    let (_d, store) = store();
    let w = store.create_run("r1", stepped()).unwrap();
    w.append(Stream::Tree, None, json!({"root": dup, "version": 1}))
        .unwrap();
    assert!(matches!(
        store.tree_at("r1", 0),
        Err(ToolError::Internal(_))
    ));

    // So is an added subtree that repeats an id within itself.
    let w = store.create_run("r2", stepped()).unwrap();
    w.append(
        Stream::Tree,
        None,
        json!({"root": node("root", "document"), "version": 0}),
    )
    .unwrap();
    let d = TreeDiff {
        from_version: 0,
        to_version: 1,
        ops: vec![TreeOp::Add {
            parent: "root".into(),
            index: 0,
            node: with(node("y", "list"), vec![node("y", "listitem")]),
        }],
    };
    w.append(Stream::Tree, None, json!({"diff": d})).unwrap();
    assert!(matches!(
        store.tree_at("r2", 1),
        Err(ToolError::Internal(_))
    ));

    // So is a new root that repeats an id.
    let w = store.create_run("r3", stepped()).unwrap();
    w.append(
        Stream::Tree,
        None,
        json!({"root": node("root", "document"), "version": 0}),
    )
    .unwrap();
    let d = TreeDiff {
        from_version: 0,
        to_version: 1,
        ops: vec![TreeOp::Root { node: dup.clone() }],
    };
    w.append(Stream::Tree, None, json!({"diff": d})).unwrap();
    assert!(matches!(
        store.tree_at("r3", 1),
        Err(ToolError::Internal(_))
    ));

    // And diffing such trees directly gives no diff rather than a panic.
    let empty = Tree {
        version: 0,
        root: node("root", "document"),
    };
    let dup = Tree {
        version: 1,
        root: dup,
    };
    assert_eq!(plumb_timeline::tree::diff(&empty, &dup), None);
    assert_eq!(plumb_timeline::tree::diff(&dup, &empty), None);
}
