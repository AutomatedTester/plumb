mod common;

use common::{hash, run, Log};
use plumb_diverge::{compare, Side};
use plumb_protocol::{
    protocol::{DivergeOutcome, DivergenceKind, FrameRef},
    timeline::{Run, RunOutcome, Stream},
};
use serde_json::json;

fn sides<'a>(r: &'a Run, a: &'a Log, b: &'a Run, z: &'a Log) -> (Side<'a>, Side<'a>) {
    (
        Side {
            run: r,
            events: &a.events,
        },
        Side {
            run: b,
            events: &z.events,
        },
    )
}

fn pair() -> (Run, Run) {
    (run("r9", RunOutcome::Fail), run("r7", RunOutcome::Pass))
}

#[test]
fn equal_timelines_are_the_same_apart_from_seq_t_run_and_cause() {
    let (r, b) = pair();
    let mut a = Log::new("r9", 7);
    a.action("Save")
        .tree("saved")
        .response("17", "https://x.test/api", 200);
    let mut z = Log::new("r7", 99);
    z.action("Save")
        .tree("saved")
        .response("4", "https://x.test/api", 200);
    // A different request id, duration and cache flag still match.
    z.events[2].body["duration_ms"] = json!(1.0);
    z.events[2].body["from_cache"] = json!(true);
    let (x, y) = sides(&r, &a, &b, &z);
    let result = compare(x, y);
    assert_eq!(result.run, "r9");
    assert_eq!(result.baseline, "r7");
    assert_eq!(result.outcome, DivergeOutcome::Same);
    assert_eq!(result.aligned, 3);
    assert_eq!(result.first, None);
    assert_eq!(result.nondeterminism, None);
}

#[test]
fn frames_periodic_polls_and_escaped_clocks_take_no_part() {
    let (r, b) = pair();
    let mut a = Log::new("r9", 0);
    a.frame(&hash('1'))
        .action("Save")
        .push(
            Stream::Network,
            json!({"phase": "request", "request": "1", "method": "GET",
                "url": "https://x.test/poll", "periodic": true}),
        )
        .push(
            Stream::Clock,
            json!({"kind": "escaped", "api": "Worker setTimeout"}),
        )
        .tree("saved");
    let mut z = Log::new("r7", 0);
    z.action("Save").frame(&hash('2')).tree("saved");
    let (x, y) = sides(&r, &a, &b, &z);
    let result = compare(x, y);
    assert_eq!(result.outcome, DivergeOutcome::Same);
    assert_eq!(result.aligned, 2);
}

#[test]
fn a_changed_event_is_named_with_its_counterpart_and_the_frames_around_it() {
    let (r, b) = pair();
    let mut a = Log::new("r9", 0);
    a.action("Save")
        .frame(&hash('1'))
        .tree("passed")
        .frame(&hash('2'))
        .action("Close");
    let mut z = Log::new("r7", 0);
    z.action("Save")
        .frame(&hash('1'))
        .tree("failed")
        .frame(&hash('3'))
        .action("Close");
    let (x, y) = sides(&r, &a, &b, &z);
    let result = compare(x, y);
    assert_eq!(result.outcome, DivergeOutcome::Diverged);
    assert_eq!(result.aligned, 1);
    let first = result.first.expect("a divergence");
    assert_eq!(first.kind, DivergenceKind::Changed);
    assert_eq!(first.event.as_ref().map(|e| e.seq), Some(2));
    assert_eq!(first.event.as_ref().map(|e| e.run.as_str()), Some("r9"));
    assert_eq!(
        first.counterpart.as_ref().map(|e| e.run.as_str()),
        Some("r7")
    );
    let f = |run: &str, seq, c| {
        Some(FrameRef {
            run: run.into(),
            seq,
            blob: hash(c),
        })
    };
    assert_eq!(first.frames.before, f("r9", 1, '1'));
    assert_eq!(first.frames.after, f("r9", 3, '2'));
    assert_eq!(first.frames.baseline_before, f("r7", 1, '1'));
    assert_eq!(first.frames.baseline_after, f("r7", 3, '3'));
    assert_eq!(
        first.line,
        "event 2 (tree): diff.ops[0].fields.name is \"passed\"; \
         the baseline r7 had \"failed\" at event 2"
    );
}

#[test]
fn a_changed_response_names_its_request_and_the_field_that_differs() {
    let (r, b) = pair();
    let mut a = Log::new("r9", 0);
    a.response("3", "https://x.test/api/runs", 500);
    let mut z = Log::new("r7", 0);
    z.response("8", "https://x.test/api/runs", 200);
    let (x, y) = sides(&r, &a, &b, &z);
    let first = compare(x, y).first.expect("a divergence");
    assert_eq!(first.kind, DivergenceKind::Changed);
    assert_eq!(
        first.line,
        "event 0 (network): GET https://x.test/api/runs: status is 500; \
         the baseline r7 had 200 at event 0"
    );
}

#[test]
fn a_changed_blob_hash_is_a_changed_event() {
    let (r, b) = pair();
    let mut a = Log::new("r9", 0);
    a.push(
        Stream::Tree,
        json!({"blob": hash('a'), "media_type": "application/json"}),
    );
    let mut z = Log::new("r7", 0);
    z.push(
        Stream::Tree,
        json!({"blob": hash('b'), "media_type": "application/json"}),
    );
    let (x, y) = sides(&r, &a, &b, &z);
    let first = compare(x, y).first.expect("a divergence");
    assert_eq!(first.kind, DivergenceKind::Changed);
}

#[test]
fn an_event_only_this_run_has_is_extra_and_the_walk_resyncs_after_it() {
    let (r, b) = pair();
    let mut a = Log::new("r9", 0);
    a.action("Save")
        .push(
            Stream::Network,
            json!({"phase": "refused", "request": "31", "method": "GET",
                "url": "https://api.example.com/v1/me"}),
        )
        .tree("saved");
    let mut z = Log::new("r7", 0);
    z.action("Save").tree("saved");
    let (x, y) = sides(&r, &a, &b, &z);
    let result = compare(x, y);
    assert_eq!(result.aligned, 1);
    let first = result.first.expect("a divergence");
    assert_eq!(first.kind, DivergenceKind::Extra);
    assert_eq!(first.event.as_ref().map(|e| e.seq), Some(1));
    assert_eq!(first.counterpart, None);
    assert_eq!(
        first.line,
        "event 1 (network): GET https://api.example.com/v1/me was refused; \
         the baseline r7 never made it"
    );
}

#[test]
fn an_event_only_the_baseline_has_is_missing() {
    let (r, b) = pair();
    let mut a = Log::new("r9", 0);
    a.action("Save").tree("saved");
    let mut z = Log::new("r7", 0);
    z.action("Save").action("Confirm").tree("saved");
    let (x, y) = sides(&r, &a, &b, &z);
    let first = compare(x, y).first.expect("a divergence");
    assert_eq!(first.kind, DivergenceKind::Missing);
    assert_eq!(first.event, None);
    assert_eq!(first.counterpart.as_ref().map(|e| e.seq), Some(1));
    assert_eq!(
        first.line,
        "r9 never had the baseline r7's event 1 (action): tap button \"Confirm\""
    );
}

#[test]
fn a_run_that_stops_early_is_missing_the_rest_and_one_that_goes_on_is_extra() {
    let (r, b) = pair();
    let mut short = Log::new("r9", 0);
    short.action("Save").frame(&hash('1'));
    let mut long = Log::new("r7", 0);
    long.action("Save").action("Close").frame(&hash('2'));
    let (x, y) = sides(&r, &short, &b, &long);
    let first = compare(x, y).first.expect("a divergence");
    assert_eq!(first.kind, DivergenceKind::Missing);
    // Nothing comes after the end of the run.
    assert_eq!(first.frames.before.map(|f| f.seq), Some(1));
    assert_eq!(first.frames.after, None);
    assert_eq!(first.frames.baseline_after.map(|f| f.seq), Some(2));

    let mut short = Log::new("r7", 0);
    short.action("Save");
    let mut long = Log::new("r9", 0);
    long.action("Save").action("Close");
    let (x, y) = sides(&r, &long, &b, &short);
    let result = compare(x, y);
    assert_eq!(result.aligned, 1);
    assert_eq!(result.first.map(|f| f.kind), Some(DivergenceKind::Extra));
}

#[test]
fn same_inputs_needs_both_dep_hashes_and_equal_ones() {
    let (mut r, mut b) = pair();
    let (a, z) = (Log::new("r9", 0), Log::new("r7", 0));
    assert!(!compare(sides(&r, &a, &b, &z).0, sides(&r, &a, &b, &z).1).same_inputs);
    r.dep_hash = Some(hash('d'));
    assert!(!compare(sides(&r, &a, &b, &z).0, sides(&r, &a, &b, &z).1).same_inputs);
    b.dep_hash = Some(hash('e'));
    assert!(!compare(sides(&r, &a, &b, &z).0, sides(&r, &a, &b, &z).1).same_inputs);
    b.dep_hash = Some(hash('d'));
    assert!(compare(sides(&r, &a, &b, &z).0, sides(&r, &a, &b, &z).1).same_inputs);
}

fn flaky(r: &mut Run, b: &mut Run) {
    r.dep_hash = Some(hash('d'));
    b.dep_hash = Some(hash('d'));
}

#[test]
fn same_inputs_with_another_outcome_names_a_differing_request_as_escaped() {
    let (mut r, mut b) = pair();
    flaky(&mut r, &mut b);
    let mut a = Log::new("r9", 0);
    a.action("Save").push(
        Stream::Network,
        json!({"phase": "refused", "request": "31", "method": "GET",
            "url": "https://api.example.com/v1/me"}),
    );
    let mut z = Log::new("r7", 0);
    z.action("Save");
    let (x, y) = sides(&r, &a, &b, &z);
    let result = compare(x, y);
    assert!(result.same_inputs);
    assert_eq!(
        result.nondeterminism.and_then(|n| n.escaped).as_deref(),
        Some("network GET https://api.example.com/v1/me")
    );
}

#[test]
fn same_inputs_with_another_outcome_names_an_escaped_clock_source() {
    let (mut r, mut b) = pair();
    flaky(&mut r, &mut b);
    let mut a = Log::new("r9", 0);
    a.push(
        Stream::Clock,
        json!({"kind": "escaped", "api": "Worker setTimeout"}),
    )
    .tree("failed");
    let mut z = Log::new("r7", 0);
    z.tree("passed");
    let (x, y) = sides(&r, &a, &b, &z);
    let result = compare(x, y);
    assert_eq!(
        result.nondeterminism.and_then(|n| n.escaped).as_deref(),
        Some("clock Worker setTimeout")
    );
}

#[test]
fn same_inputs_with_another_outcome_names_a_pass_through_request() {
    let (mut r, mut b) = pair();
    flaky(&mut r, &mut b);
    let mut a = Log::new("r9", 0);
    a.push(
        Stream::Network,
        json!({"phase": "response", "request": "2", "method": "POST",
            "url": "https://live.test/rpc", "status": 200,
            "answered_by": {"kind": "pass_through", "host": "live.test"}}),
    )
    .tree("failed");
    let mut z = Log::new("r7", 0);
    z.push(Stream::Network, a.events[0].body.clone())
        .tree("passed");
    let (x, y) = sides(&r, &a, &b, &z);
    let result = compare(x, y);
    assert_eq!(
        result.nondeterminism.and_then(|n| n.escaped).as_deref(),
        Some("network POST https://live.test/rpc")
    );
}

#[test]
fn same_inputs_with_another_outcome_and_no_known_source_still_says_so() {
    let (mut r, mut b) = pair();
    flaky(&mut r, &mut b);
    let mut a = Log::new("r9", 0);
    a.tree("failed");
    let mut z = Log::new("r7", 0);
    z.tree("passed");
    let (x, y) = sides(&r, &a, &b, &z);
    let result = compare(x, y);
    let n = result.nondeterminism.expect("nondeterminism");
    assert_eq!(n.escaped, None);
}

#[test]
fn no_nondeterminism_without_same_inputs_or_without_another_outcome() {
    let (mut r, mut b) = pair();
    let mut a = Log::new("r9", 0);
    a.tree("failed");
    let mut z = Log::new("r7", 0);
    z.tree("passed");
    // Different inputs: the change explains the difference.
    let (x, y) = sides(&r, &a, &b, &z);
    assert_eq!(compare(x, y).nondeterminism, None);
    // Same inputs, same outcome: nothing to explain.
    flaky(&mut r, &mut b);
    r.outcome = RunOutcome::Pass;
    let (x, y) = sides(&r, &a, &b, &z);
    assert_eq!(compare(x, y).nondeterminism, None);
}

#[test]
fn long_values_are_cut_so_the_line_stays_one_short_line() {
    let (r, b) = pair();
    let mut a = Log::new("r9", 0);
    a.push(Stream::Log, json!({"text": "x".repeat(5000)}));
    let mut z = Log::new("r7", 0);
    z.push(Stream::Log, json!({"text": "y\n".repeat(5000)}));
    let (x, y) = sides(&r, &a, &b, &z);
    let line = compare(x, y).first.expect("a divergence").line;
    assert!(line.len() < 400, "{line}");
    assert!(!line.contains('\n'), "{line}");
}

#[test]
fn long_urls_and_deep_paths_are_cut_too() {
    let (r, b) = pair();
    let url = format!("https://x.test/{}", "é".repeat(10_000));
    let mut a = Log::new("r9", 0);
    a.response("1", &url, 500);
    let mut z = Log::new("r7", 0);
    z.response("2", &url, 200);
    let (x, y) = sides(&r, &a, &b, &z);
    let line = compare(x, y).first.expect("a divergence").line;
    assert!(line.chars().count() <= 300, "{line}");

    let deep = |leaf: &str| {
        let mut v = json!(leaf);
        for _ in 0..500 {
            v = json!({ "k".repeat(20): v });
        }
        v
    };
    let mut a = Log::new("r9", 0);
    a.push(Stream::Log, deep("a"));
    let mut z = Log::new("r7", 0);
    z.push(Stream::Log, deep("b"));
    let (x, y) = sides(&r, &a, &b, &z);
    let line = compare(x, y).first.expect("a divergence").line;
    assert!(line.chars().count() <= 300, "{line}");
}

#[test]
fn a_changed_response_body_hash_is_a_changed_event() {
    let (r, b) = pair();
    let mut a = Log::new("r9", 0);
    a.response("1", "https://x.test/api", 200);
    a.events[0].body["response_body"] = json!(hash('a'));
    let mut z = Log::new("r7", 0);
    z.response("2", "https://x.test/api", 200);
    z.events[0].body["response_body"] = json!(hash('b'));
    let (x, y) = sides(&r, &a, &b, &z);
    let first = compare(x, y).first.expect("a divergence");
    assert_eq!(first.kind, DivergenceKind::Changed);
    assert!(first.line.contains("response_body is"), "{}", first.line);
}

#[test]
fn several_extra_events_in_a_row_are_extra_not_changed() {
    let (r, b) = pair();
    let mut a = Log::new("r9", 0);
    a.action("A").action("X").action("Y").action("B");
    let mut z = Log::new("r7", 0);
    z.action("A").action("B");
    let (x, y) = sides(&r, &a, &b, &z);
    let first = compare(x, y).first.expect("a divergence");
    assert_eq!(first.kind, DivergenceKind::Extra);
    assert_eq!(first.event.map(|e| e.seq), Some(1));

    let (x, y) = sides(&r, &z, &b, &a);
    let first = compare(x, y).first.expect("a divergence");
    assert_eq!(first.kind, DivergenceKind::Missing);
}

#[test]
fn events_are_walked_in_seq_order_whatever_order_they_come_in() {
    let (r, b) = pair();
    let mut a = Log::new("r9", 0);
    a.action("Save")
        .frame(&hash('1'))
        .tree("passed")
        .frame(&hash('2'));
    a.events.reverse();
    let mut z = Log::new("r7", 0);
    z.action("Save").frame(&hash('1')).tree("failed");
    let (x, y) = sides(&r, &a, &b, &z);
    let result = compare(x, y);
    assert_eq!(result.aligned, 1);
    let first = result.first.expect("a divergence");
    assert_eq!(first.kind, DivergenceKind::Changed);
    assert_eq!(first.frames.before.map(|f| f.seq), Some(1));
    assert_eq!(first.frames.after.map(|f| f.seq), Some(3));
}

#[test]
fn a_real_clock_start_matches_whatever_its_wall_time() {
    let (r, b) = pair();
    let start = |wall: &str, mode: &str| json!({"kind": "start", "mode": mode, "wall": wall});
    let mut a = Log::new("r9", 0);
    a.push(Stream::Clock, start("2026-12-20T10:00:00Z", "real"));
    let mut z = Log::new("r7", 0);
    z.push(Stream::Clock, start("2026-12-20T11:30:00Z", "real"));
    let (x, y) = sides(&r, &a, &b, &z);
    assert_eq!(compare(x, y).outcome, DivergeOutcome::Same);

    // A virtual clock's start is pinned, so a different one is a change.
    let mut a = Log::new("r9", 0);
    a.push(Stream::Clock, start("2000-01-01T00:00:00Z", "virtual"));
    let mut z = Log::new("r7", 0);
    z.push(Stream::Clock, start("2000-01-02T00:00:00Z", "virtual"));
    let (x, y) = sides(&r, &a, &b, &z);
    assert_eq!(compare(x, y).outcome, DivergeOutcome::Diverged);
}
