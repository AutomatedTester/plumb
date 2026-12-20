//! Pruning: a passing run that can never be an accepted baseline again is
//! removed once it is older than the window, and so are blobs no run
//! refers to.

mod common;

use std::time::{Duration, SystemTime};

use common::{stepped, store};
use plumb_protocol::timeline::{RunOutcome, Stream};
use plumb_timeline::{RunOptions, Store, TimelineWriter};
use serde_json::json;

const C0: &str = "0000000000000000000000000000000000000000";
const C1: &str = "1111111111111111111111111111111111111111";

/// Records a run with one frame whose image is `png`.
fn record(
    store: &Store,
    id: &str,
    test: Option<&str>,
    commit: Option<&str>,
    started: &str,
    outcome: Option<RunOutcome>,
    png: &str,
) {
    let w = store
        .create_run(
            id,
            RunOptions {
                started_at: format!("2026-12-20T{started}Z"),
                test: test.map(str::to_string),
                commit: commit.map(str::to_string),
                ..stepped()
            },
        )
        .unwrap();
    let blob = w.put_blob(png.as_bytes()).unwrap();
    w.append(
        Stream::Frame,
        None,
        json!({"blob": blob.0, "media_type": "image/png"}),
    )
    .unwrap();
    match outcome {
        Some(o) => w.finish(o).unwrap(),
        // Still running: the writer stays open.
        None => std::mem::forget(w),
    }
}

fn ids(store: &Store) -> Vec<String> {
    store.runs().unwrap().into_iter().map(|r| r.id).collect()
}

fn later() -> SystemTime {
    SystemTime::now() + Duration::from_secs(3600)
}

#[test]
fn an_older_pass_of_the_same_test_at_the_same_commit_goes() {
    let (_d, store) = store();
    record(
        &store,
        "r1",
        Some("t"),
        Some(C0),
        "09:00:00",
        Some(RunOutcome::Pass),
        "a",
    );
    record(
        &store,
        "r2",
        Some("t"),
        Some(C0),
        "10:00:00",
        Some(RunOutcome::Pass),
        "b",
    );
    let pruned = store.prune(later()).unwrap();
    assert_eq!(pruned.runs, vec!["r1".to_string()]);
    assert_eq!(ids(&store), ["r2"]);
    // r1's frame was its alone; r2's stays.
    assert_eq!(pruned.blobs, 1);
    assert_eq!(store.blobs().len().unwrap(), 1);
}

#[test]
fn every_run_that_can_still_be_a_baseline_or_explain_one_stays() {
    let (_d, store) = store();
    // The last pass at each commit is a baseline for that commit and its
    // descendants.
    record(
        &store,
        "r1",
        Some("t"),
        Some(C0),
        "09:00:00",
        Some(RunOutcome::Pass),
        "a",
    );
    record(
        &store,
        "r2",
        Some("t"),
        Some(C1),
        "10:00:00",
        Some(RunOutcome::Pass),
        "b",
    );
    // Another test at the same commit.
    record(
        &store,
        "r3",
        Some("u"),
        Some(C1),
        "09:00:00",
        Some(RunOutcome::Pass),
        "c",
    );
    // Failures are what divergence explains.
    record(
        &store,
        "r4",
        Some("t"),
        Some(C1),
        "08:00:00",
        Some(RunOutcome::Fail),
        "d",
    );
    // Runs without a test or a commit are only compared by name.
    record(
        &store,
        "r5",
        None,
        Some(C1),
        "07:00:00",
        Some(RunOutcome::Pass),
        "e",
    );
    record(
        &store,
        "r6",
        Some("t"),
        None,
        "07:00:00",
        Some(RunOutcome::Pass),
        "f",
    );
    // A tool error, and a run still going.
    record(
        &store,
        "r7",
        Some("t"),
        Some(C1),
        "07:00:00",
        Some(RunOutcome::ToolError),
        "g",
    );
    record(&store, "r8", Some("t"), Some(C1), "07:00:00", None, "h");
    let blobs = store.blobs().len().unwrap();
    let pruned = store.prune(later()).unwrap();
    assert!(pruned.runs.is_empty(), "{:?}", pruned.runs);
    assert_eq!(pruned.blobs, 0);
    assert_eq!(ids(&store).len(), 8);
    assert_eq!(store.blobs().len().unwrap(), blobs);
}

#[test]
fn nothing_inside_the_window_goes() {
    let (_d, store) = store();
    record(
        &store,
        "r1",
        Some("t"),
        Some(C0),
        "09:00:00",
        Some(RunOutcome::Pass),
        "a",
    );
    record(
        &store,
        "r2",
        Some("t"),
        Some(C0),
        "10:00:00",
        Some(RunOutcome::Pass),
        "b",
    );
    let pruned = store
        .prune(SystemTime::now() - Duration::from_secs(3600))
        .unwrap();
    assert!(pruned.runs.is_empty());
    assert_eq!(pruned.blobs, 0);
    assert_eq!(ids(&store), ["r1", "r2"]);
}

#[test]
fn a_blob_another_run_shares_stays() {
    let (_d, store) = store();
    record(
        &store,
        "r1",
        Some("t"),
        Some(C0),
        "09:00:00",
        Some(RunOutcome::Pass),
        "same",
    );
    record(
        &store,
        "r2",
        Some("t"),
        Some(C0),
        "10:00:00",
        Some(RunOutcome::Pass),
        "same",
    );
    let pruned = store.prune(later()).unwrap();
    assert_eq!(pruned.runs, ["r1"]);
    assert_eq!(pruned.blobs, 0);
    assert_eq!(store.blobs().len().unwrap(), 1);
}

#[test]
fn a_blob_named_anywhere_in_an_event_body_stays() {
    let (_d, store) = store();
    let w = store.create_run("r1", stepped()).unwrap();
    let body = w.put_blob(b"response").unwrap();
    w.append(
        Stream::Network,
        None,
        json!({"phase": "response", "request": "1", "method": "GET",
            "url": "https://x.test/", "status": 200, "response_body": body.0}),
    )
    .unwrap();
    w.finish(RunOutcome::Pass).unwrap();
    // A blob nothing names, stored before the cutoff.
    store.blobs().put(b"orphan").unwrap();
    let pruned = store.prune(later()).unwrap();
    assert_eq!(pruned.blobs, 1);
    assert!(store.blobs().contains(&body).unwrap());
}
