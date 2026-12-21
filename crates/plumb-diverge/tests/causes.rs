//! A difference that starts in a service is reported from what the test
//! saw, with the events behind it in its trace as causes.

mod common;

use std::collections::BTreeMap;

use common::{run, Log};
use plumb_diverge::{compare, compare_with, Options, Side};
use plumb_protocol::{
    protocol::{DivergeOutcome, DivergeResult, DivergenceKind},
    timeline::{Origin, RunOutcome, Stream},
};
use serde_json::{json, Value};

const QUOTE: &str = "http://127.0.0.1:4002/quote";
const RULES: &str = "SELECT percent FROM discount_tiers WHERE code = $1";

/// A run on a virtual clock whose events share a moment and a cause for
/// each action, as an action's do.
struct Trace {
    log: Log,
    trace: String,
    cause: String,
    t: u64,
}

impl Trace {
    fn new(run: &str) -> Trace {
        let mut log = Log::new(run, 0);
        log.push(
            Stream::Clock,
            json!({"kind": "start", "mode": "virtual", "wall": "2026-12-21T09:00:00Z", "seed": 0}),
        );
        log.events[0].t = 0;
        log.events[0].cause = None;
        Trace {
            log,
            trace: String::new(),
            cause: String::new(),
            t: 0,
        }
    }

    /// Starts an action, with trace ids no other run has.
    fn tap(&mut self, name: &str) -> &mut Trace {
        self.t += 1_000;
        self.cause = format!("{}-{}", self.log.run, self.log.events.len());
        self.trace = format!("{}-{name}", self.log.run);
        self.push(
            "browser",
            Stream::Action,
            json!({"intent": "tap", "role": "button", "name": name}),
        )
    }

    fn push(&mut self, process: &str, stream: Stream, body: Value) -> &mut Trace {
        self.log.push(stream, body);
        let e = self.log.events.last_mut().unwrap();
        e.t = self.t;
        e.cause = Some(self.cause.clone());
        e.origin = Some(Origin {
            trace_id: Some(self.trace.clone()),
            ..Origin::process(process)
        });
        self
    }

    fn query(&mut self, statement: &str, rows: u64) -> &mut Trace {
        self.push(
            "service:pricing",
            Stream::Service,
            json!({"kind": "query", "database": "pricing", "statement": statement, "rows": rows,
                "duration_ms": self.log.run.len()}),
        )
    }

    fn answer(&mut self, process: &str, method: &str, url: &str, body: &str) -> &mut Trace {
        self.push(
            process,
            Stream::Network,
            json!({"phase": "response", "request": format!("{}-1", self.log.run), "method": method,
                "url": url, "status": 200, "response_body": body}),
        )
    }

    fn screen(&mut self, total: &str) -> &mut Trace {
        self.push(
            "browser",
            Stream::Tree,
            json!({"diff": {"from_version": 1, "to_version": 2, "ops": [{"op": "root", "node": {
                "id": "n0", "role": "main", "name": "", "states": [], "actions": [],
                "bounds": {"x": 0.0, "y": 0.0, "width": 10.0, "height": 10.0},
                "children": [{"id": "n1", "role": "status", "name": total, "states": [],
                    "actions": [], "children": [],
                    "bounds": {"x": 0.0, "y": 0.0, "width": 5.0, "height": 5.0}}]}}]}}),
        )
    }
}

fn blobs(hash: &str) -> Option<Vec<u8>> {
    let total = match hash {
        "sha256:a" => 4200,
        "sha256:b" => 4000,
        _ => return None,
    };
    Some(
        json!({"currency": "GBP", "total_cents": total})
            .to_string()
            .into_bytes(),
    )
}

fn diverge(a: &Trace, z: &Trace, periodic: &BTreeMap<String, Vec<String>>) -> DivergeResult {
    let (r, b) = (run("r9", RunOutcome::Fail), run("r7", RunOutcome::Pass));
    compare_with(
        Side {
            run: &r,
            events: &a.log.events,
        },
        Side {
            run: &b,
            events: &z.log.events,
        },
        &Options {
            periodic: Some(periodic),
            blob: Some(&blobs),
        },
    )
}

fn check(a: &Trace, z: &Trace) -> DivergeResult {
    diverge(a, z, &BTreeMap::new())
}

/// The checkout applying a discount code: the query, the pricing service's
/// answer, the cart's answer, the total on screen.
fn checkout(run: &str, rows: u64, body: &str, total: &str) -> Trace {
    let mut t = Trace::new(run);
    t.tap("Apply")
        .query(RULES, rows)
        .answer("service:cart", "POST", QUOTE, body)
        .answer("browser", "PUT", "http://shop.test/api/carts/1/code", body)
        .screen(total);
    t
}

#[test]
fn a_changed_total_names_the_service_call_and_the_query_behind_it() {
    let a = checkout("r9", 2, "sha256:a", "Total £42.00");
    let z = checkout("r7", 1, "sha256:b", "Total £40.00");
    let result = check(&a, &z);
    assert_eq!(result.outcome, DivergeOutcome::Diverged);
    // A moment's concurrent events are compared before its tap.
    assert_eq!(result.aligned, 1, "the clock");
    let first = result.first.unwrap();
    assert_eq!(first.kind, DivergenceKind::Changed);
    assert_eq!(first.process.as_deref(), Some("browser"));
    assert_eq!(first.event.unwrap().seq, 5);
    assert_eq!(first.counterpart.unwrap().seq, 5);
    let causes = first.causes.unwrap();
    let seqs: Vec<_> = causes
        .iter()
        .map(|c| (c.process.as_str(), c.seq, c.baseline_seq))
        .collect();
    assert_eq!(
        seqs,
        [
            ("browser", Some(4), Some(4)),
            ("service:cart", Some(3), Some(3)),
            ("service:pricing", Some(2), Some(2)),
        ]
    );
    assert_eq!(
        causes[1].line,
        format!("service:cart's POST {QUOTE}: response_body.total_cents is 4200, was 4000")
    );
    assert_eq!(
        causes[2].line,
        format!("service:pricing's query {RULES}: rows is 2, was 1")
    );
    assert!(
        first.line.starts_with("event 5 (tree): ") && first.line.contains("Total £42.00"),
        "{}",
        first.line
    );
    assert!(
        first
            .line
            .ends_with(&format!(" because {}", causes[2].line)),
        "{}",
        first.line
    );
    assert!(
        first.line.contains(&format!(" because {}", causes[1].line)),
        "{}",
        first.line
    );
}

#[test]
fn with_nothing_on_screen_the_report_starts_from_the_answer_the_client_got() {
    let build = |run: &str, rows, body: &str| {
        let mut t = Trace::new(run);
        t.tap("Apply").query(RULES, rows).answer(
            "plumb",
            "POST",
            "http://127.0.0.1:4001/api/carts",
            body,
        );
        t
    };
    let first = check(&build("r9", 2, "sha256:a"), &build("r7", 1, "sha256:b"))
        .first
        .unwrap();
    assert_eq!(first.process.as_deref(), Some("plumb"));
    assert_eq!(first.causes.unwrap().len(), 1);
}

#[test]
fn a_difference_that_stays_in_a_service_is_reported_itself() {
    let build = |run: &str, rows| {
        let mut t = Trace::new(run);
        t.tap("Apply").query(RULES, rows).screen("Total £40.00");
        t
    };
    let first = check(&build("r9", 2), &build("r7", 1)).first.unwrap();
    assert_eq!(first.process.as_deref(), Some("service:pricing"));
    assert_eq!(first.causes, None);
    assert_eq!(
        first.line,
        format!("event 2 (service): service:pricing's query {RULES}: rows is 2; the baseline r7 had 1 at event 2")
    );
}

#[test]
fn an_extra_call_and_a_missing_one_are_causes_too() {
    let mut a = Trace::new("r9");
    a.tap("Apply")
        .answer("service:cart", "POST", QUOTE, "sha256:a")
        .screen("Total £42.00");
    let mut z = Trace::new("r7");
    z.tap("Apply")
        .query(RULES, 1)
        .answer("service:cart", "POST", QUOTE, "sha256:b")
        .screen("Total £40.00");
    let causes = check(&a, &z).first.unwrap().causes.unwrap();
    assert_eq!(causes.len(), 2, "{causes:?}");
    assert_eq!((causes[1].seq, causes[1].baseline_seq), (None, Some(2)));
    assert_eq!(
        causes[1].line,
        format!("service:pricing's query {RULES} returning 1 row never happened")
    );
    let causes = check(&z, &a).first.unwrap().causes.unwrap();
    assert_eq!((causes[1].seq, causes[1].baseline_seq), (Some(2), None));
    assert_eq!(
        causes[1].line,
        format!("service:pricing's query {RULES} returning 1 row is new")
    );
}

#[test]
fn a_query_whose_text_changed_is_one_change() {
    let build = |run: &str, statement: &str, body: &str, total: &str| {
        let mut t = Trace::new(run);
        t.tap("Apply")
            .query(statement, 1)
            .answer("service:cart", "POST", QUOTE, body)
            .screen(total);
        t
    };
    let causes = check(
        &build("r9", "SELECT max(percent) FROM t", "sha256:a", "42"),
        &build("r7", "SELECT min(percent) FROM t", "sha256:b", "40"),
    )
    .first
    .unwrap()
    .causes
    .unwrap();
    assert_eq!(causes.len(), 2, "{causes:?}");
    assert_eq!((causes[1].seq, causes[1].baseline_seq), (Some(2), Some(2)));
}

#[test]
fn services_that_interleave_differently_are_the_same() {
    let mut a = Trace::new("r9");
    a.tap("Apply")
        .query("SELECT 1", 1)
        .query("SELECT 2", 1)
        .screen("40");
    let mut z = Trace::new("r7");
    z.tap("Apply")
        .query("SELECT 2", 1)
        .query("SELECT 1", 1)
        .screen("40");
    assert_eq!(check(&a, &z).outcome, DivergeOutcome::Same);
}

#[test]
fn an_earlier_action_that_matched_is_not_a_cause() {
    let build = |run: &str, rows, body: &str, total: &str| {
        let mut t = checkout(run, 1, "sha256:b", "Total £40.00");
        t.tap("Remove").query(RULES, rows).answer(
            "browser",
            "DELETE",
            "http://shop.test/api/carts/1/code",
            body,
        );
        t.screen(total);
        t
    };
    let first = check(
        &build("r9", 2, "sha256:a", "Total £42.00"),
        &build("r7", 1, "sha256:b", "Total £41.00"),
    )
    .first
    .unwrap();
    let causes = first.causes.unwrap();
    assert_eq!(
        causes.iter().map(|c| c.seq).collect::<Vec<_>>(),
        [Some(8), Some(7)]
    );
}

#[test]
fn spans_job_ids_durations_and_declared_periodic_jobs_take_no_part() {
    let job = |t: &mut Trace, name: &str, id: &str| {
        t.push(
            "service:cart",
            Stream::Service,
            json!({"kind": "job", "phase": "started", "queue": "jobs", "job": name, "id": id}),
        );
    };
    let mut a = Trace::new("r9");
    a.tap("Pay");
    job(&mut a, "order-email", "7");
    job(&mut a, "order-email-retry", "8");
    a.push(
        "service:pricing",
        Stream::Span,
        json!({"name": "SELECT", "kind": "client", "start_unix_nano": "1", "end_unix_nano": "2"}),
    );
    let mut z = Trace::new("r7");
    z.tap("Pay");
    job(&mut z, "order-email", "1");
    let names = |service: &str| {
        BTreeMap::from([(service.to_string(), vec!["order-email-retry".to_string()])])
    };
    assert_eq!(
        diverge(&a, &z, &names("cart")).outcome,
        DivergeOutcome::Same
    );
    // Another service's periodic work is not this one's.
    assert_eq!(
        diverge(&a, &z, &names("pricing")).outcome,
        DivergeOutcome::Diverged
    );
}

#[test]
fn a_run_from_before_events_had_origins_still_compares() {
    let mut a = Trace::new("r9");
    a.tap("Apply").screen("40");
    let mut z = Trace::new("r7");
    z.tap("Apply").screen("40");
    for e in &mut z.log.events {
        e.origin = None;
    }
    assert_eq!(check(&a, &z).outcome, DivergeOutcome::Same);
    // The process a service event happened in does count.
    let mut a = Trace::new("r9");
    a.tap("Apply").query("SELECT 1", 1);
    let mut z = Trace::new("r7");
    z.tap("Apply").query("SELECT 1", 1);
    z.log.events[2].origin = Some(Origin::process("service:cart"));
    assert_eq!(check(&a, &z).outcome, DivergeOutcome::Diverged);
}

#[test]
fn a_service_call_first_in_the_run_is_not_the_apps_origin() {
    let build = |run: &str, app: &str| {
        let mut t = Trace::new(run);
        t.tap("Apply")
            .answer("service:cart", "POST", QUOTE, "sha256:a")
            .answer("browser", "GET", &format!("{app}/api"), "sha256:a");
        t
    };
    assert_eq!(
        check(
            &build("r9", "http://127.0.0.1:5000"),
            &build("r7", "http://127.0.0.1:6000")
        )
        .outcome,
        DivergeOutcome::Same
    );
}

#[test]
fn many_causes_are_capped_and_the_line_keeps_the_deepest() {
    let build = |run: &str, rows, total: &str| {
        let mut t = Trace::new(run);
        t.tap("Apply");
        for i in 0..100 {
            t.query(&format!("SELECT {i} FROM a_table_with_a_long_name"), rows);
        }
        t.screen(total);
        t
    };
    let first = check(&build("r9", 2, "42"), &build("r7", 1, "40"))
        .first
        .unwrap();
    let causes = first.causes.unwrap();
    assert_eq!(causes.len(), 32);
    assert_eq!(causes[0].seq, Some(101));
    assert_eq!(causes[31].seq, Some(2));
    assert!(first.line.chars().count() <= 700, "{}", first.line);
    assert!(first.line.ends_with(&causes[31].line), "{}", first.line);
    assert!(first.line.contains(" more, "), "{}", first.line);
}

#[test]
fn a_browser_event_that_differs_first_is_reported_as_before() {
    let mut a = Trace::new("r9");
    a.tap("Apply").screen("42").query(RULES, 1);
    let mut z = Trace::new("r7");
    z.tap("Apply").screen("40").query(RULES, 1);
    let (r, b) = (run("r9", RunOutcome::Fail), run("r7", RunOutcome::Pass));
    let first = compare(
        Side {
            run: &r,
            events: &a.log.events,
        },
        Side {
            run: &b,
            events: &z.log.events,
        },
    )
    .first
    .unwrap();
    assert_eq!(first.event.unwrap().seq, 2);
    assert_eq!(first.process.as_deref(), Some("browser"));
    assert_eq!(first.causes, None);
    assert!(!first.line.contains("because"), "{}", first.line);
}
