//! History predicates checked against a table of cases.

mod common;

use common::{stepped, store};
use plumb_protocol::{
    protocol::HistoryPredicate::{self, Before, Never, Once},
    timeline::{Event, Stream},
    tool::ToolError,
};
use plumb_timeline::{TimelineReader, TimelineWriter};
use serde_json::json;

/// Writes one event per letter, its body `{"k": "<letter>"}`, and evaluates
/// the predicate with subject and other matching a letter each.
fn check(
    log: &str,
    predicate: HistoryPredicate,
    subject: &str,
    other: Option<&str>,
) -> Result<(bool, Vec<u64>), ToolError> {
    let (_d, store) = store();
    let w = store.create_run("r1", stepped()).unwrap();
    for k in log.chars() {
        w.append(Stream::Action, None, json!({"k": k.to_string()}))
            .unwrap();
    }
    let is = |k: &str| {
        let k = k.to_string();
        move |e: &Event| e.body["k"] == k.as_str()
    };
    let subject = is(subject);
    let other = other.map(is);
    store.history(
        "r1",
        predicate,
        &subject,
        other.as_ref().map(|o| o as &dyn Fn(&Event) -> bool),
    )
}

/// log, predicate, subject, other, holds, deciding events.
type Case = (
    &'static str,
    HistoryPredicate,
    &'static str,
    Option<&'static str>,
    bool,
    &'static [u64],
);

#[test]
fn history_predicates_pass_a_table_of_cases() {
    #[rustfmt::skip]
    let cases: &[Case] = &[
        // log     predicate subj other     holds  events
        ("",       Once,   "a", None,      false, &[]),
        ("a",      Once,   "a", None,      true,  &[0]),
        ("xax",    Once,   "a", None,      true,  &[1]),
        ("aa",     Once,   "a", None,      false, &[0, 1]),
        ("axa",    Once,   "a", None,      false, &[0, 2]),
        ("xyz",    Once,   "a", None,      false, &[]),
        ("",       Never,  "a", None,      true,  &[]),
        ("xyz",    Never,  "a", None,      true,  &[]),
        ("xay",    Never,  "a", None,      false, &[1]),
        ("aaa",    Never,  "a", None,      false, &[0, 1, 2]),
        ("ab",     Before, "a", Some("b"), true,  &[0, 1]),
        ("xaxb",   Before, "a", Some("b"), true,  &[1, 3]),
        ("aab",    Before, "a", Some("b"), true,  &[0, 2]),
        ("aba",    Before, "a", Some("b"), true,  &[0, 1]),
        ("ba",     Before, "a", Some("b"), false, &[1, 0]),
        ("bab",    Before, "a", Some("b"), false, &[1, 0]),
        ("a",      Before, "a", Some("b"), false, &[0]),
        ("b",      Before, "a", Some("b"), false, &[0]),
        ("",       Before, "a", Some("b"), false, &[]),
    ];
    for &(log, predicate, subject, other, holds, events) in cases {
        assert_eq!(
            check(log, predicate, subject, other),
            Ok((holds, events.to_vec())),
            "{predicate:?} {subject} {other:?} over {log:?}"
        );
    }
}

#[test]
fn before_needs_another_event_to_compare_with() {
    assert!(matches!(
        check("ab", Before, "a", None),
        Err(ToolError::Internal(_))
    ));
}

#[test]
fn once_and_never_take_no_other_event() {
    for p in [Once, Never] {
        assert!(matches!(
            check("ab", p, "a", Some("b")),
            Err(ToolError::Internal(_))
        ));
    }
}

#[test]
fn history_of_an_unknown_run_is_a_tool_error() {
    let (_d, store) = store();
    assert!(matches!(
        store.history("nope", Never, &|_| true, None),
        Err(ToolError::Internal(_))
    ));
}
