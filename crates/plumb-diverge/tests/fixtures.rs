//! The reports the live view is tested with, the `diverge.json` of
//! `checkout-fail` and `discount-fail` in `testdata/timelines`, are what
//! comparing each run with its passing one answers.

use std::{fs, path::PathBuf};

use plumb_diverge::{compare_with, fit, Options, Side};
use plumb_protocol::timeline::{Event, Run};
use serde_json::Value;

fn timelines() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../testdata/timelines")
}

fn read(run: &str) -> (Run, Vec<Event>) {
    let dir = timelines().join(run);
    let meta = fs::read_to_string(dir.join("run.json")).unwrap();
    let events = fs::read_to_string(dir.join("events.jsonl")).unwrap();
    (
        serde_json::from_str(&meta).unwrap(),
        events
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect(),
    )
}

#[test]
fn the_discount_sample_is_what_comparing_its_runs_answers() {
    assert_sample("discount-fail", "discount-pass");
}

#[test]
fn the_checkout_sample_is_what_comparing_its_runs_answers() {
    assert_sample("checkout-fail", "checkout-pass");
}

fn assert_sample(failed: &str, passed: &str) {
    let (run, events) = read(failed);
    let (baseline, baseline_events) = read(passed);
    let blob = |hash: &str| {
        let name = hash.strip_prefix("sha256:")?;
        fs::read(timelines().join("blobs").join(name)).ok()
    };
    let answer = compare_with(
        Side {
            run: &run,
            events: &events,
        },
        Side {
            run: &baseline,
            events: &baseline_events,
        },
        &Options {
            blob: Some(&blob),
            ..Options::default()
        },
    );
    let answer = fit(answer, 1 << 20, &mut |_| {
        panic!("the sample report fits, so no part of it is stored")
    })
    .unwrap();

    let path = timelines().join(failed).join("diverge.json");
    let sample: Value = serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap();
    let answer = serde_json::to_value(answer).unwrap();
    assert_eq!(
        answer,
        sample,
        "testdata/timelines/{failed}/diverge.json should be:\n{}",
        serde_json::to_string_pretty(&answer).unwrap()
    );
}
