mod common;

use common::{hash, run, Log};
use plumb_diverge::{compare, fit, Side};
use plumb_protocol::{
    protocol::DivergeResult, timeline::RunOutcome, timeline::Stream, tool::ToolResult,
};
use serde_json::{json, Value};

fn diverged(size: usize) -> DivergeResult {
    let (r, b) = (run("r9", RunOutcome::Fail), run("r7", RunOutcome::Pass));
    let mut a = Log::new("r9", 0);
    a.push(Stream::Log, json!({"text": "a".repeat(size)}));
    let mut z = Log::new("r7", 0);
    z.push(Stream::Log, json!({"text": "b".repeat(size)}));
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

fn size(result: &DivergeResult) -> u64 {
    serde_json::to_vec(result).unwrap().len() as u64
}

#[test]
fn bytes_is_the_size_of_the_reply_it_is_in() {
    let mut put = |_: &[u8]| -> ToolResult<String> { panic!("nothing to store") };
    let result = fit(diverged(10), 1 << 20, &mut put).unwrap();
    assert!(result.bytes > 0);
    assert_eq!(result.bytes, size(&result));
}

#[test]
fn bodies_that_do_not_fit_become_blob_refs() {
    let mut stored: Vec<Vec<u8>> = vec![];
    let mut put = |bytes: &[u8]| -> ToolResult<String> {
        stored.push(bytes.to_vec());
        Ok(hash(char::from(b'0' + stored.len() as u8)))
    };
    let result = fit(diverged(10_000), 4096, &mut put).unwrap();
    assert!(result.bytes <= 4096, "{} bytes", result.bytes);
    assert_eq!(result.bytes, size(&result));
    let first = result.first.unwrap();
    let event = first.event.unwrap();
    assert_eq!(
        event.body,
        json!({"blob": hash('1'), "media_type": "application/json"})
    );
    assert_eq!(
        first.counterpart.unwrap().body,
        json!({"blob": hash('2'), "media_type": "application/json"})
    );
    let body: Value = serde_json::from_slice(&stored[0]).unwrap();
    assert_eq!(body["text"].as_str().map(str::len), Some(10_000));
}

#[test]
fn a_body_that_fits_stays_inline() {
    let mut put = |_: &[u8]| -> ToolResult<String> { panic!("nothing to store") };
    let result = fit(diverged(100), 4096, &mut put).unwrap();
    assert_eq!(
        result.first.unwrap().event.unwrap().body["text"]
            .as_str()
            .map(str::len),
        Some(100)
    );
}

#[test]
fn a_failure_to_store_is_the_tools() {
    let mut put = |_: &[u8]| -> ToolResult<String> {
        Err(plumb_protocol::tool::ToolError::Internal(
            "disk full".into(),
        ))
    };
    assert!(fit(diverged(10_000), 1024, &mut put).is_err());
}

#[test]
fn the_larger_body_goes_first_and_a_body_that_fits_stays() {
    let (r, b) = (run("r9", RunOutcome::Fail), run("r7", RunOutcome::Pass));
    let mut a = Log::new("r9", 0);
    a.push(Stream::Log, json!({"text": "small"}));
    let mut z = Log::new("r7", 0);
    z.push(Stream::Log, json!({"text": "b".repeat(10_000)}));
    let result = compare(
        Side {
            run: &r,
            events: &a.events,
        },
        Side {
            run: &b,
            events: &z.events,
        },
    );
    let mut stored = 0;
    let mut put = |_: &[u8]| -> ToolResult<String> {
        stored += 1;
        Ok(hash('1'))
    };
    let result = fit(result, 4096, &mut put).unwrap();
    assert_eq!(stored, 1);
    let first = result.first.unwrap();
    assert_eq!(first.event.unwrap().body, json!({"text": "small"}));
    assert_eq!(first.counterpart.unwrap().body["blob"], json!(hash('1')));
}

#[test]
fn every_kind_of_reply_matches_the_schema() {
    let (r, b) = (run("r9", RunOutcome::Fail), run("r7", RunOutcome::Pass));
    let logs = |names: &[&str], run: &str| {
        let mut log = Log::new(run, 0);
        log.frame(&hash('f'));
        for n in names {
            log.action(n);
        }
        log
    };
    let mut put = |_: &[u8]| -> ToolResult<String> { Ok(hash('9')) };
    for (mine, theirs) in [
        (vec!["a", "b"], vec!["a", "b"]),
        (vec!["a", "x"], vec!["a", "b"]),
        (vec!["a"], vec!["a", "b"]),
        (vec!["a", "b"], vec!["a"]),
    ] {
        let (a, z) = (logs(&mine, "r9"), logs(&theirs, "r7"));
        let result = compare(
            Side {
                run: &r,
                events: &a.events,
            },
            Side {
                run: &b,
                events: &z.events,
            },
        );
        let result = fit(result, 1 << 20, &mut put).unwrap();
        check(&result);
    }
    // Bodies cut to blob refs, and nondeterminism, are in the schema too.
    let (mut r, mut b) = (r, b);
    r.dep_hash = Some(hash('d'));
    b.dep_hash = Some(hash('d'));
    let mut a = Log::new("r9", 0);
    a.push(Stream::Log, json!({"text": "a".repeat(10_000)}));
    let mut z = Log::new("r7", 0);
    z.push(Stream::Log, json!({"text": "b".repeat(10_000)}));
    let result = compare(
        Side {
            run: &r,
            events: &a.events,
        },
        Side {
            run: &b,
            events: &z.events,
        },
    );
    assert!(result.nondeterminism.is_some());
    check(&fit(result, 2048, &mut put).unwrap());
}

fn check(result: &DivergeResult) {
    {
        let value = serde_json::to_value(&result).unwrap();
        let errors = plumb_protocol::validate::errors(
            plumb_protocol::validate::Schema::Protocol,
            "DivergeResult",
            &value,
        );
        assert!(errors.is_empty(), "{value}: {errors:?}");
    }
}
