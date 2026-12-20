//! Pruning: removing runs by id, safely, and collecting blobs no run names.
//! Which runs go is plumb-diverge's call (`baseline::superseded`).

mod common;

use std::time::{Duration, SystemTime};

use common::{stepped, store};
use plumb_protocol::timeline::{RunOutcome, Stream};
use plumb_timeline::{Hash, Store, TimelineWriter};
use serde_json::json;

/// Records a finished run with one frame whose image is `png`.
fn record(store: &Store, id: &str, png: &str) -> Hash {
    let w = store.create_run(id, stepped()).unwrap();
    let blob = w.put_blob(png.as_bytes()).unwrap();
    w.append(
        Stream::Frame,
        None,
        json!({"blob": blob.0, "media_type": "image/png"}),
    )
    .unwrap();
    w.finish(RunOutcome::Pass).unwrap();
    blob
}

fn ids(store: &Store) -> Vec<String> {
    store.runs().unwrap().into_iter().map(|r| r.id).collect()
}

fn later() -> SystemTime {
    SystemTime::now() + Duration::from_secs(3600)
}

fn earlier() -> SystemTime {
    SystemTime::now() - Duration::from_secs(3600)
}

#[test]
fn runs_named_and_older_than_the_cutoff_are_removed_whole() {
    let (_d, store) = store();
    record(&store, "r1", "a");
    record(&store, "r2", "b");
    let removed = store.remove_runs(&["r1", "nope"], later()).unwrap();
    assert_eq!(removed, ["r1"]);
    assert_eq!(ids(&store), ["r2"]);
    // Nothing half-removed is left where runs are listed.
    let left: Vec<_> = std::fs::read_dir(store.root().join("runs"))
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(left, ["r2"]);
}

#[test]
fn a_run_newer_than_the_cutoff_or_still_going_stays() {
    let (_d, store) = store();
    record(&store, "r1", "a");
    let w = store.create_run("r2", stepped()).unwrap();
    assert!(store.remove_runs(&["r1"], earlier()).unwrap().is_empty());
    assert!(store.remove_runs(&["r2"], later()).unwrap().is_empty());
    assert_eq!(ids(&store), ["r1", "r2"]);
    drop(w);
}

#[test]
fn blobs_no_run_names_go_once_older_than_the_cutoff() {
    let (_d, store) = store();
    let named = record(&store, "r1", "frame");
    let w = store.create_run("r2", stepped()).unwrap();
    let body = w.put_blob(b"response").unwrap();
    w.append(
        Stream::Network,
        None,
        json!({"phase": "response", "request": "1", "method": "GET",
            "url": "https://x.test/", "status": 200, "response_body": body.0}),
    )
    .unwrap();
    w.finish(RunOutcome::Pass).unwrap();
    let orphan = store.blobs().put(b"orphan").unwrap();

    let kept = store.collect_blobs(earlier()).unwrap();
    assert_eq!((kept.removed, kept.kept_all_because), (0, None));

    let gc = store.collect_blobs(later()).unwrap();
    assert_eq!(gc.removed, 1);
    assert_eq!(gc.kept_all_because, None);
    assert!(store.blobs().contains(&named).unwrap());
    assert!(store.blobs().contains(&body).unwrap());
    assert!(!store.blobs().contains(&orphan).unwrap());
}

#[test]
fn a_blob_stored_again_counts_as_new() {
    let (_d, store) = store();
    let orphan = store.blobs().put(b"orphan").unwrap();
    std::thread::sleep(Duration::from_millis(20));
    let cutoff = SystemTime::now();
    std::thread::sleep(Duration::from_millis(20));
    // A writer about to name it stores it again.
    store.blobs().put(b"orphan").unwrap();
    assert_eq!(store.collect_blobs(cutoff).unwrap().removed, 0);
    assert!(store.blobs().contains(&orphan).unwrap());
}

#[test]
fn an_unreadable_run_keeps_every_blob_and_says_why() {
    let (_d, store) = store();
    record(&store, "r1", "a");
    store.blobs().put(b"orphan").unwrap();
    std::fs::write(store.root().join("runs/r1/events.jsonl"), "not json\n").unwrap();
    let gc = store.collect_blobs(later()).unwrap();
    assert_eq!(gc.removed, 0);
    let why = gc.kept_all_because.expect("a reason");
    assert!(why.contains("r1"), "{why}");
}

#[test]
fn a_directory_that_is_not_a_run_is_ignored() {
    let (_d, store) = store();
    std::fs::create_dir(store.root().join("runs").join("not a run")).unwrap();
    store.blobs().put(b"orphan").unwrap();
    let gc = store.collect_blobs(later()).unwrap();
    assert_eq!((gc.removed, gc.kept_all_because), (1, None));
}
