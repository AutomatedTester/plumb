//! The hashed, acyclic dependency layer.
//!
//! Every node's hash covers the content of its input files and the hashes of
//! the nodes it depends on, so a change anywhere below a node changes its
//! hash. Targets that depend on each other in a cycle collapse into one node.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use plumb_protocol::tool::{ToolError, ToolResult};
use sha2::{Digest, Sha256};

use crate::Target;

/// One node of the acyclic graph: a target, or a cycle of targets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Node {
    /// The target id, or the sorted member ids joined with `+` for a cycle.
    pub id: String,
    /// The targets this node stands for, sorted.
    pub members: Vec<String>,
    /// Ids of the nodes this one depends on, sorted.
    pub deps: Vec<String>,
    /// `sha256:<64 hex digits>` over inputs and dependency hashes.
    pub hash: String,
}

/// The hashed graph, in dependency order (a node comes after its deps).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Graph {
    order: Vec<String>,
    nodes: BTreeMap<String, Node>,
    node_of: BTreeMap<String, String>,
}

impl Graph {
    /// Builds the graph from targets, hashing input files read from disk.
    /// Input paths are hashed relative to `root`, so the same tree hashes the
    /// same wherever it is checked out.
    pub fn new(root: &Path, targets: &[Target]) -> ToolResult<Graph> {
        let mut by_id: BTreeMap<&str, &Target> = BTreeMap::new();
        for t in targets {
            if by_id.insert(&t.id, t).is_some() {
                return Err(internal(format!("duplicate target id {}", t.id)));
            }
        }
        for t in targets {
            if let Some(d) = t.deps.iter().find(|d| !by_id.contains_key(d.as_str())) {
                return Err(internal(format!(
                    "target {} depends on unknown target {d}",
                    t.id
                )));
            }
        }

        let mut graph = Graph {
            order: Vec::new(),
            nodes: BTreeMap::new(),
            node_of: BTreeMap::new(),
        };
        // Tarjan yields components dependencies-first, which is the order
        // the hashes need.
        for members in strongly_connected(&by_id) {
            let id = members.join("+");
            for m in &members {
                graph.node_of.insert(m.clone(), id.clone());
            }
            let deps: BTreeSet<String> = members
                .iter()
                .flat_map(|m| by_id[m.as_str()].deps.iter())
                .map(|d| graph.node_of[d].clone())
                .filter(|d| *d != id)
                .collect();
            let deps: Vec<String> = deps.into_iter().collect();
            let hash = node_hash(root, &members, &by_id, &deps, &graph.nodes)?;
            graph.order.push(id.clone());
            graph.nodes.insert(
                id.clone(),
                Node {
                    id,
                    members,
                    deps,
                    hash,
                },
            );
        }
        Ok(graph)
    }

    /// Nodes in dependency order.
    pub fn nodes(&self) -> impl Iterator<Item = &Node> {
        self.order.iter().map(|id| &self.nodes[id])
    }

    pub fn node(&self, id: &str) -> Option<&Node> {
        self.nodes.get(id)
    }

    /// The node a target belongs to.
    pub fn node_of(&self, target: &str) -> Option<&Node> {
        self.node_of.get(target).and_then(|id| self.nodes.get(id))
    }

    /// The given nodes and every node that depends on them, directly or not.
    pub fn dependents(&self, ids: &[&str]) -> BTreeSet<String> {
        let mut out: BTreeSet<String> = ids
            .iter()
            .filter(|id| self.nodes.contains_key(**id))
            .map(|id| id.to_string())
            .collect();
        // Dependency order means one forward pass reaches every dependent.
        for n in self.nodes() {
            if n.deps.iter().any(|d| out.contains(d)) {
                out.insert(n.id.clone());
            }
        }
        out
    }
}

fn node_hash(
    root: &Path,
    members: &[String],
    by_id: &BTreeMap<&str, &Target>,
    deps: &[String],
    done: &BTreeMap<String, Node>,
) -> ToolResult<String> {
    let mut h = Sha256::new();
    let mut field = |tag: &str, bytes: &[u8]| {
        h.update(tag.as_bytes());
        h.update((bytes.len() as u64).to_le_bytes());
        h.update(bytes);
    };
    for m in members {
        field("target", m.as_bytes());
        let mut stamps: Vec<&String> = by_id[m.as_str()].stamps.iter().collect();
        stamps.sort();
        for stamp in stamps {
            field("stamp", stamp.as_bytes());
        }
        let mut inputs: Vec<(String, &Path)> = by_id[m.as_str()]
            .inputs
            .iter()
            .map(|p| (relative(root, p), p.as_path()))
            .collect();
        inputs.sort();
        inputs.dedup();
        for (rel, path) in inputs {
            let bytes = std::fs::read(path)
                .map_err(|e| internal(format!("cannot read input {}: {e}", path.display())))?;
            field("path", rel.as_bytes());
            field("content", &bytes);
        }
    }
    for d in deps {
        field("dep", done[d].hash.as_bytes());
    }
    Ok(format!("sha256:{}", hex(&h.finalize())))
}

/// The path relative to `root` with `/` separators, or as given if it lies
/// outside the root.
fn relative(root: &Path, p: &Path) -> String {
    let rel = p.strip_prefix(root).unwrap_or(p);
    rel.components()
        .map(|c| c.as_os_str().to_string_lossy())
        .collect::<Vec<_>>()
        .join("/")
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    bytes.iter().fold(String::new(), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    })
}

/// Tarjan's algorithm. Returns components with sorted members, each after
/// every component it depends on. Visits in id order, so the result does
/// not depend on the order targets were given in.
fn strongly_connected(by_id: &BTreeMap<&str, &Target>) -> Vec<Vec<String>> {
    struct State<'a> {
        by_id: &'a BTreeMap<&'a str, &'a Target>,
        index: BTreeMap<&'a str, usize>,
        low: BTreeMap<&'a str, usize>,
        stack: Vec<&'a str>,
        on_stack: BTreeSet<&'a str>,
        out: Vec<Vec<String>>,
    }

    fn visit<'a>(s: &mut State<'a>, v: &'a str) {
        let i = s.index.len();
        s.index.insert(v, i);
        s.low.insert(v, i);
        s.stack.push(v);
        s.on_stack.insert(v);
        let mut deps: Vec<&str> = s.by_id[v].deps.iter().map(String::as_str).collect();
        deps.sort_unstable();
        for w in deps {
            let w = *s.by_id.get_key_value(w).expect("checked").0;
            if !s.index.contains_key(w) {
                visit(s, w);
                let lw = s.low[w];
                let lv = s.low.get_mut(v).expect("visited");
                *lv = (*lv).min(lw);
            } else if s.on_stack.contains(w) {
                let iw = s.index[w];
                let lv = s.low.get_mut(v).expect("visited");
                *lv = (*lv).min(iw);
            }
        }
        if s.low[v] == s.index[v] {
            let mut comp = Vec::new();
            loop {
                let w = s.stack.pop().expect("on stack");
                s.on_stack.remove(w);
                comp.push(w.to_string());
                if w == v {
                    break;
                }
            }
            comp.sort();
            s.out.push(comp);
        }
    }

    let mut s = State {
        by_id,
        index: BTreeMap::new(),
        low: BTreeMap::new(),
        stack: Vec::new(),
        on_stack: BTreeSet::new(),
        out: Vec::new(),
    };
    for v in by_id.keys() {
        if !s.index.contains_key(v) {
            visit(&mut s, v);
        }
    }
    s.out
}

fn internal(msg: impl Into<String>) -> ToolError {
    ToolError::Internal(msg.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::TargetKind;
    use std::fs;
    use std::path::PathBuf;

    struct Tree(tempfile::TempDir);

    impl Tree {
        fn new(files: &[(&str, &str)]) -> Tree {
            let t = Tree(tempfile::tempdir().unwrap());
            for (p, c) in files {
                t.write(p, c);
            }
            t
        }
        fn root(&self) -> &Path {
            self.0.path()
        }
        fn path(&self, p: &str) -> PathBuf {
            self.root().join(p)
        }
        fn write(&self, p: &str, c: &str) {
            let p = self.path(p);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, c).unwrap();
        }
        fn target(&self, id: &str, inputs: &[&str], deps: &[&str]) -> Target {
            Target {
                id: id.into(),
                kind: TargetKind::Library,
                inputs: inputs.iter().map(|p| self.path(p)).collect(),
                deps: deps.iter().map(|d| d.to_string()).collect(),
                stamps: Vec::new(),
            }
        }
    }

    /// a <- b <- c, and d on its own.
    fn chain(t: &Tree) -> Vec<Target> {
        vec![
            t.target("c", &["c.rs"], &["b"]),
            t.target("a", &["a.rs"], &[]),
            t.target("d", &["d.rs"], &[]),
            t.target("b", &["b.rs"], &["a"]),
        ]
    }

    fn files() -> Vec<(&'static str, &'static str)> {
        vec![("a.rs", "a"), ("b.rs", "b"), ("c.rs", "c"), ("d.rs", "d")]
    }

    fn hash(g: &Graph, id: &str) -> String {
        g.node(id).unwrap().hash.clone()
    }

    #[test]
    fn hashes_are_sha256_hex() {
        let t = Tree::new(&files());
        let g = Graph::new(t.root(), &chain(&t)).unwrap();
        for n in g.nodes() {
            let hex = n.hash.strip_prefix("sha256:").expect("prefix");
            assert_eq!(hex.len(), 64);
            assert!(hex
                .chars()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()));
        }
    }

    #[test]
    fn nodes_come_after_their_dependencies() {
        let t = Tree::new(&files());
        let g = Graph::new(t.root(), &chain(&t)).unwrap();
        let order: Vec<_> = g.nodes().map(|n| n.id.as_str()).collect();
        let pos = |id| order.iter().position(|o| *o == id).unwrap();
        assert!(pos("a") < pos("b"));
        assert!(pos("b") < pos("c"));
        assert_eq!(order.len(), 4);
    }

    #[test]
    fn the_same_tree_hashes_the_same_wherever_it_lives() {
        let t1 = Tree::new(&files());
        let t2 = Tree::new(&files());
        let g1 = Graph::new(t1.root(), &chain(&t1)).unwrap();
        let g2 = Graph::new(t2.root(), &chain(&t2)).unwrap();
        for id in ["a", "b", "c", "d"] {
            assert_eq!(hash(&g1, id), hash(&g2, id), "{id}");
        }
    }

    #[test]
    fn target_order_does_not_change_hashes() {
        let t = Tree::new(&files());
        let mut targets = chain(&t);
        let g1 = Graph::new(t.root(), &targets).unwrap();
        targets.reverse();
        let g2 = Graph::new(t.root(), &targets).unwrap();
        assert_eq!(g1, g2);
    }

    #[test]
    fn a_change_moves_the_hash_of_the_node_and_its_dependents_only() {
        let t = Tree::new(&files());
        let before = Graph::new(t.root(), &chain(&t)).unwrap();
        t.write("b.rs", "b changed");
        let after = Graph::new(t.root(), &chain(&t)).unwrap();
        assert_eq!(hash(&before, "a"), hash(&after, "a"));
        assert_ne!(hash(&before, "b"), hash(&after, "b"));
        assert_ne!(hash(&before, "c"), hash(&after, "c"));
        assert_eq!(hash(&before, "d"), hash(&after, "d"));
    }

    #[test]
    fn renaming_an_input_changes_the_hash() {
        let t = Tree::new(&[("x/one.rs", "same")]);
        let g1 = Graph::new(t.root(), &[t.target("a", &["x/one.rs"], &[])]).unwrap();
        t.write("x/two.rs", "same");
        let g2 = Graph::new(t.root(), &[t.target("a", &["x/two.rs"], &[])]).unwrap();
        assert_ne!(hash(&g1, "a"), hash(&g2, "a"));
    }

    #[test]
    fn identical_content_in_different_targets_hashes_differently() {
        let t = Tree::new(&[("a.rs", "same"), ("b.rs", "same")]);
        let g = Graph::new(
            t.root(),
            &[t.target("a", &["a.rs"], &[]), t.target("b", &["b.rs"], &[])],
        )
        .unwrap();
        assert_ne!(hash(&g, "a"), hash(&g, "b"));
    }

    #[test]
    fn a_stamp_changes_the_hash_of_the_node_and_its_dependents() {
        let t = Tree::new(&files());
        let before = Graph::new(t.root(), &chain(&t)).unwrap();
        let mut targets = chain(&t);
        targets[3].stamps = vec!["rustc 1.99.0".into()];
        let after = Graph::new(t.root(), &targets).unwrap();
        assert_eq!(hash(&before, "a"), hash(&after, "a"));
        assert_ne!(hash(&before, "b"), hash(&after, "b"));
        assert_ne!(hash(&before, "c"), hash(&after, "c"));
    }

    #[test]
    fn cycles_collapse_to_one_node() {
        let t = Tree::new(&[("x", "x"), ("y", "y"), ("z", "z"), ("w", "w")]);
        let g = Graph::new(
            t.root(),
            &[
                t.target("x", &["x"], &["y"]),
                t.target("y", &["y"], &["z"]),
                t.target("z", &["z"], &["x"]),
                t.target("w", &["w"], &["y"]),
            ],
        )
        .unwrap();
        let cycle = g.node_of("y").unwrap();
        assert_eq!(cycle.id, "x+y+z");
        assert_eq!(cycle.members, ["x", "y", "z"]);
        assert!(cycle.deps.is_empty(), "no self edge: {:?}", cycle.deps);
        assert_eq!(g.node_of("x").unwrap().id, "x+y+z");
        assert_eq!(g.node("w").unwrap().deps, ["x+y+z"]);
        assert_eq!(g.nodes().count(), 2);
    }

    #[test]
    fn a_self_dependency_is_not_an_edge() {
        let t = Tree::new(&[("a", "a")]);
        let g = Graph::new(t.root(), &[t.target("a", &["a"], &["a"])]).unwrap();
        assert_eq!(g.node("a").unwrap().deps, Vec::<String>::new());
    }

    #[test]
    fn dependents_are_transitive_and_include_the_start() {
        let t = Tree::new(&files());
        let g = Graph::new(t.root(), &chain(&t)).unwrap();
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<BTreeSet<_>>();
        assert_eq!(g.dependents(&["a"]), s(&["a", "b", "c"]));
        assert_eq!(g.dependents(&["c"]), s(&["c"]));
        assert_eq!(g.dependents(&["d", "b"]), s(&["b", "c", "d"]));
    }

    #[test]
    fn an_unknown_dependency_is_a_tool_error() {
        let t = Tree::new(&[("a", "a")]);
        let err = Graph::new(t.root(), &[t.target("a", &["a"], &["ghost"])]).unwrap_err();
        assert!(matches!(err, ToolError::Internal(m) if m.contains("ghost")));
    }

    #[test]
    fn a_missing_input_is_a_tool_error() {
        let t = Tree::new(&[]);
        let err = Graph::new(t.root(), &[t.target("a", &["nope.rs"], &[])]).unwrap_err();
        assert!(matches!(err, ToolError::Internal(m) if m.contains("nope.rs")));
    }

    #[test]
    fn duplicate_target_ids_are_a_tool_error() {
        let t = Tree::new(&[("a", "a")]);
        let a = t.target("a", &["a"], &[]);
        let err = Graph::new(t.root(), &[a.clone(), a]).unwrap_err();
        assert!(matches!(err, ToolError::Internal(m) if m.contains("duplicate")));
    }
}
