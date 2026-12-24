//! Processes that start others, ended together.

#![cfg(windows)]

use std::{
    io::{BufRead, BufReader, Read},
    os::windows::io::AsRawHandle,
    process::{Child, Command, Stdio},
    sync::mpsc,
    time::{Duration, Instant},
};

use spul_process::{end_all_with_this_process, Family};

const LONG: Duration = Duration::from_secs(20);
const PARENT: &str = "SPUL_TEST_PARENT";

/// This test binary, run again as `the_parent`: a process that says what it
/// is told to be, starts one that runs for a minute, and waits for it.
fn parent(kind: &str) -> Child {
    Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "the_parent", "--nocapture"])
        .env(PARENT, kind)
        .stdout(Stdio::piped())
        .spawn()
        .unwrap()
}

/// Not a test of its own: what [`parent`] runs.
#[test]
fn the_parent() {
    let Ok(kind) = std::env::var(PARENT) else {
        return;
    };
    if kind == "takes all with it" {
        end_all_with_this_process().unwrap();
    }
    // Its child writes where it does, so that a reader of its output is
    // held up until both have ended.
    let mut child = Command::new("ping")
        .args(["-n", "60", "127.0.0.1"])
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    println!("\nstarted");
    child.wait().unwrap();
}

/// Reads until the parent says it has started its child.
fn started(parent: &mut Child) -> impl Read {
    let mut out = BufReader::new(parent.stdout.take().unwrap());
    let mut line = String::new();
    while line.trim() != "started" {
        line.clear();
        assert_ne!(out.read_line(&mut line).unwrap(), 0, "it never started");
    }
    out
}

/// How long it took until nothing could write to `out` any more.
fn closed(mut out: impl Read) -> Duration {
    let start = Instant::now();
    let _ = out.read_to_end(&mut Vec::new());
    start.elapsed()
}

#[test]
fn ending_a_family_ends_what_its_process_started() {
    let mut parent = parent("plain");
    let family = Family::of(parent.as_raw_handle()).unwrap();
    let out = started(&mut parent);
    assert!(!family.is_gone());
    assert!(family.end(LONG), "some still run");
    assert!(family.is_gone());
    assert!(closed(out) < LONG);
    parent.wait().unwrap();
}

#[test]
fn a_family_outlives_its_first_process_until_it_is_dropped() {
    let mut parent = parent("plain");
    let family = Family::of(parent.as_raw_handle()).unwrap();
    let out = started(&mut parent);
    parent.kill().unwrap();
    parent.wait().unwrap();
    assert!(!family.is_gone(), "what it started still runs");
    drop(family);
    assert!(closed(out) < LONG);
}

#[test]
fn a_family_that_is_let_go_runs_on() {
    let mut parent = parent("plain");
    // Ends them after the test, whatever became of the other one.
    let outer = Family::of(parent.as_raw_handle()).unwrap();
    let family = Family::of(parent.as_raw_handle()).unwrap();
    let out = started(&mut parent);
    family.let_go();
    drop(family);
    // What Windows ends is gone a moment later, and with both gone nothing
    // could write there.
    let (tell, ended) = mpsc::channel();
    std::thread::spawn(move || tell.send(closed(out)));
    let ended = ended.recv_timeout(Duration::from_secs(1));
    assert_eq!(ended, Err(mpsc::RecvTimeoutError::Timeout), "they ended");
    assert!(parent.try_wait().unwrap().is_none(), "the first was ended");
    assert!(outer.end(LONG), "some still run");
    parent.wait().unwrap();
}

#[test]
fn what_a_killed_process_started_ends_with_it_if_it_asked_for_that() {
    let mut parent = parent("takes all with it");
    let out = started(&mut parent);
    parent.kill().unwrap();
    assert!(closed(out) < LONG);
    parent.wait().unwrap();
}
