//! Tree events compare by the tree each cause leaves behind, not by version
//! counters or by how the probe split its changes into diffs.

mod common;

use common::{run, Log};
use plumb_diverge::{compare, Side};
use plumb_protocol::{
    protocol::{DivergeOutcome, DivergenceKind},
    timeline::{Run, RunOutcome, Stream},
};
use serde_json::{json, Value};

fn node(id: &str, name: &str, children: Vec<Value>) -> Value {
    json!({"id": id, "role": "button", "name": name, "states": [], "actions": ["press"],
        "bounds": {"x": 0.0, "y": 0.0, "width": 10.0, "height": 10.0}, "children": children})
}

/// A page with a root and two buttons, `n1` and `n2`.
fn page(log: &mut Log, version: u64) -> &mut Log {
    let root = node(
        "n0",
        "page",
        vec![node("n1", "Save", vec![]), node("n2", "Undo", vec![])],
    );
    log.push(
        Stream::Tree,
        json!({"diff": {"from_version": version, "to_version": version + 1,
            "ops": [{"op": "root", "node": root}]}}),
    )
}

fn diff(log: &mut Log, from: u64, ops: Value) -> &mut Log {
    log.push(
        Stream::Tree,
        json!({"diff": {"from_version": from, "to_version": from + 1, "ops": ops}}),
    )
}

fn rename(id: &str, name: &str) -> Value {
    json!({"op": "change", "id": id, "fields": {"name": name}})
}

/// Gives events `from..` of `log` the cause `cause`.
fn caused(log: &mut Log, from: usize, cause: &str) {
    for e in log.events.iter_mut().skip(from) {
        e.cause = Some(cause.to_string());
    }
}

fn result(a: &Log, z: &Log) -> plumb_protocol::protocol::DivergeResult {
    let (r, b): (Run, Run) = (run("r9", RunOutcome::Fail), run("r7", RunOutcome::Pass));
    compare(
        Side {
            run: &r,
            events: &a.events,
        },
        Side {
            run: &b,
            events: &z.events,
        },
    )
}

#[test]
fn changes_split_into_more_diffs_reach_the_same_tree() {
    let mut a = Log::new("r9", 0);
    page(&mut a, 0).action("Save");
    diff(
        &mut a,
        1,
        json!([rename("n1", "Saving"), rename("n2", "Redo")]),
    );
    caused(&mut a, 2, "r9-save");
    a.action("Close");

    let mut z = Log::new("r7", 0);
    page(&mut z, 4).action("Save");
    diff(&mut z, 5, json!([rename("n1", "Saving")]));
    diff(&mut z, 6, json!([rename("n2", "Redo")]));
    caused(&mut z, 2, "r7-save");
    z.action("Close");

    let result = result(&a, &z);
    assert_eq!(result.outcome, DivergeOutcome::Same, "{:?}", result.first);
}

#[test]
fn a_different_tree_is_reported_by_where_it_differs() {
    let mut a = Log::new("r9", 0);
    page(&mut a, 0).action("Save");
    diff(
        &mut a,
        1,
        json!([rename("n1", "Saving"), rename("n2", "Undo!")]),
    );
    caused(&mut a, 2, "r9-save");

    let mut z = Log::new("r7", 0);
    page(&mut z, 0).action("Save");
    diff(&mut z, 1, json!([rename("n1", "Saving")]));
    diff(&mut z, 2, json!([rename("n2", "Redo")]));
    caused(&mut z, 2, "r7-save");

    let first = result(&a, &z).first.expect("a divergence");
    assert_eq!(first.kind, DivergenceKind::Changed);
    assert_eq!(first.event.as_ref().map(|e| e.seq), Some(2));
    assert_eq!(first.counterpart.as_ref().map(|e| e.seq), Some(3));
    assert!(
        first.line.contains("tree.children[1].name is \"Undo!\""),
        "{}",
        first.line
    );
}

#[test]
fn the_tree_a_cause_leaves_counts_even_when_the_next_cause_ends_the_same() {
    // Both runs end with the same tree, but only one shows "Saving" after
    // the save, before the close.
    let mut a = Log::new("r9", 0);
    page(&mut a, 0).action("Save");
    diff(&mut a, 1, json!([rename("n1", "Saving")]));
    caused(&mut a, 2, "r9-save");
    a.action("Close");
    diff(&mut a, 2, json!([rename("n1", "Done")]));

    let mut z = Log::new("r7", 0);
    page(&mut z, 0).action("Save").action("Close");
    diff(&mut z, 1, json!([rename("n1", "Done")]));

    let first = result(&a, &z).first.expect("a divergence");
    assert_eq!(first.kind, DivergenceKind::Extra);
    assert_eq!(first.event.as_ref().map(|e| e.seq), Some(2));
}

#[test]
fn node_ids_do_not_count() {
    let mut a = Log::new("r9", 0);
    page(&mut a, 0).action("Save");
    diff(
        &mut a,
        1,
        json!([{"op": "add", "parent": "n0", "index": 2, "node": node("n3", "Toast", vec![])}]),
    );
    let mut z = Log::new("r7", 0);
    page(&mut z, 0).action("Save");
    diff(
        &mut z,
        1,
        json!([{"op": "add", "parent": "n0", "index": 2, "node": node("n9", "Toast", vec![])}]),
    );
    let result = result(&a, &z);
    assert_eq!(result.outcome, DivergeOutcome::Same, "{:?}", result.first);
}

#[test]
fn diffs_with_no_tree_before_them_compare_without_their_versions() {
    let mut a = Log::new("r9", 0);
    a.action("Save");
    diff(&mut a, 6, json!([rename("n1", "Saving")]));
    let mut z = Log::new("r7", 0);
    z.action("Save");
    diff(&mut z, 5, json!([rename("n1", "Saving")]));
    let result = result(&a, &z);
    assert_eq!(result.outcome, DivergeOutcome::Same, "{:?}", result.first);
}

// ------------------------------------------------------- from the review

#[test]
fn an_evidence_snapshot_in_one_run_leaves_its_tree_followed() {
    let mut a = Log::new("r9", 0);
    page(&mut a, 0).action("Save");
    a.push(
        Stream::Tree,
        json!({"blob": common::hash('e'), "media_type": "application/json"}),
    );
    diff(&mut a, 1, json!([rename("n1", "Saving")]));
    a.action("Close");
    diff(&mut a, 2, json!([rename("n1", "Done")]));

    let mut z = Log::new("r7", 0);
    page(&mut z, 0).action("Save");
    diff(&mut z, 1, json!([rename("n1", "Saving")]));
    z.action("Close");
    diff(&mut z, 2, json!([rename("n1", "Done!")]));

    // The evidence is extra; after it, the trees still compare as trees.
    let first = result(&a, &z).first.expect("a divergence");
    assert_eq!(first.kind, DivergenceKind::Extra);
    assert_eq!(first.event.as_ref().map(|e| e.seq), Some(2));
    // Without the evidence, the last trees differ by the button's name.
    let mut a = a;
    a.events.remove(2);
    let first = result(&a, &z).first.expect("a divergence");
    assert!(
        first.line.contains("tree.children[0].name"),
        "{}",
        first.line
    );
}

#[test]
fn tree_events_with_no_cause_do_not_merge_across_other_events() {
    // A banner shows and goes again; only one run shows it.
    let mut a = Log::new("r9", 0);
    page(&mut a, 0);
    diff(&mut a, 1, json!([rename("n1", "Error")]));
    a.action("Retry");
    diff(&mut a, 2, json!([rename("n1", "Save")]));
    let mut z = Log::new("r7", 0);
    page(&mut z, 0).action("Retry");
    diff(&mut z, 1, json!([rename("n1", "Save")]));
    for log in [&mut a, &mut z] {
        for e in log.events.iter_mut().filter(|e| e.stream == Stream::Tree) {
            e.cause = None;
        }
    }
    let first = result(&a, &z).first.expect("a divergence");
    assert_eq!(first.event.as_ref().map(|e| e.seq), Some(1));
}

#[test]
fn a_root_op_followed_by_more_ops_starts_a_known_tree() {
    let root = node("n0", "page", vec![node("n1", "Save", vec![])]);
    let ops = |name: &str| json!([{"op": "root", "node": root}, rename("n1", name)]);
    let mut a = Log::new("r9", 0);
    diff(&mut a, 3, ops("Go"));
    let mut z = Log::new("r7", 0);
    diff(&mut z, 0, ops("Stop"));
    let first = result(&a, &z).first.expect("a divergence");
    assert!(
        first.line.contains("tree.children[0].name"),
        "{}",
        first.line
    );
}
