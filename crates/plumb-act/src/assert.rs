//! State assertions read the settled tree once; history assertions ask the
//! timeline. Neither retries.

use plumb_protocol::{
    protocol::{
        AssertHistoryParams, AssertResult, AssertStateParams, Error, ErrorKind, EventMatcher,
        HistoryPredicate, Locator, Node, Outcome, StateExpectation,
    },
    timeline::{Event, Stream},
};
use plumb_semantic::Resolution;
use plumb_timeline::TimelineReader;
use serde_json::Value;

use crate::{
    pipeline::{describe, describe_locator, find, has_state, look_at_tree, visible},
    ActResult, Actor,
};

pub(crate) async fn assert_state(
    actor: &Actor<'_>,
    params: &AssertStateParams,
) -> ActResult<AssertResult> {
    let (_, root) = actor.tree.snapshot().await?;
    let wanted = describe_locator(&params.locator);
    let result = |outcome, detail: String| AssertResult {
        outcome,
        detail,
        events: None,
    };
    match (actor.resolve)(&root, &params.locator)? {
        Resolution::None => {
            let only_hidden = params.expect
                == StateExpectation {
                    visible: Some(false),
                    ..StateExpectation::default()
                };
            Ok(if only_hidden {
                result(
                    Outcome::Pass,
                    format!("nothing matches {wanted}, so it is not visible"),
                )
            } else {
                result(Outcome::Fail, format!("nothing matches {wanted}"))
            })
        }
        Resolution::Ambiguous(candidates) => Err(Error::new(
            ErrorKind::Ambiguous,
            format!("{wanted} matches {} nodes", candidates.len()),
        )
        .with_candidates(candidates)
        .with_next(look_at_tree(&params.session))),
        Resolution::One(id) => {
            let node = find(&root, &id).ok_or_else(|| {
                Error::new(
                    ErrorKind::ToolError,
                    format!("the resolver chose {id}, which is not in the tree"),
                )
            })?;
            let misses = mismatches(node, &params.expect);
            Ok(if misses.is_empty() {
                result(Outcome::Pass, format!("{} is as expected", describe(node)))
            } else {
                result(
                    Outcome::Fail,
                    format!("{}: {}", describe(node), misses.join("; ")),
                )
            })
        }
    }
}

fn mismatches(n: &Node, e: &StateExpectation) -> Vec<String> {
    let mut out = Vec::new();
    let word = |b: bool, yes: &str, no: &str| if b { yes.to_owned() } else { no.to_owned() };
    if let Some(want) = e.visible {
        if visible(n) != want {
            out.push(format!(
                "expected {}, but it is {}",
                word(want, "visible", "not visible"),
                word(!want, "visible", "not visible")
            ));
        }
    }
    if let Some(want) = e.enabled {
        let enabled = !has_state(n, "disabled");
        if enabled != want {
            out.push(format!(
                "expected {}, but it is {}",
                word(want, "enabled", "disabled"),
                word(enabled, "enabled", "disabled")
            ));
        }
    }
    if let Some(want) = &e.value {
        let found = n.value.as_deref().unwrap_or_default();
        if found != want {
            out.push(format!("expected value {want:?}, found {found:?}"));
        }
    }
    if let Some(want) = &e.name {
        if &n.name != want {
            out.push(format!("expected name {want:?}, found {:?}", n.name));
        }
    }
    out
}

/// Evaluates a history predicate over one run's timeline.
pub fn assert_history(
    timeline: &dyn TimelineReader,
    run: &str,
    params: &AssertHistoryParams,
) -> ActResult<AssertResult> {
    for m in std::iter::once(&params.subject).chain(&params.other) {
        let within = m.locator.as_ref().is_some_and(|l| l.within.is_some());
        if within && m.stream != Stream::Action {
            // A diff names an added node's parent only by id, so what is
            // around it cannot be told from the event alone.
            return Err(Error::new(
                ErrorKind::InvalidParams,
                "within is only supported on action matchers",
            ));
        }
    }
    let other = match (params.predicate, &params.other) {
        (HistoryPredicate::Before, None) => {
            return Err(Error::new(
                ErrorKind::InvalidParams,
                "before needs another event matcher in other",
            ))
        }
        (HistoryPredicate::Before, Some(o)) => Some(o),
        _ => None,
    };
    let subject = |e: &Event| matches(&params.subject, e);
    let other_fn = other.map(|o| move |e: &Event| matches(o, e));
    let (held, events) = timeline.history(
        run,
        params.predicate,
        &subject,
        other_fn.as_ref().map(|f| f as &dyn Fn(&Event) -> bool),
    )?;
    let seqs = events
        .iter()
        .map(u64::to_string)
        .collect::<Vec<_>>()
        .join(", ");
    let detail = match params.predicate {
        HistoryPredicate::Once if held => format!("happened once, at event {seqs}"),
        HistoryPredicate::Once if events.is_empty() => "never happened".to_owned(),
        HistoryPredicate::Once => format!("happened {} times, at events {seqs}", events.len()),
        HistoryPredicate::Never if held => "never happened".to_owned(),
        HistoryPredicate::Never => format!("happened {} times, at events {seqs}", events.len()),
        HistoryPredicate::Before if held => format!("happened first, at events {seqs}"),
        HistoryPredicate::Before => format!("did not happen first; events {seqs}"),
    };
    Ok(AssertResult {
        outcome: if held { Outcome::Pass } else { Outcome::Fail },
        detail,
        events: Some(events),
    })
}

/// Whether an event matches: same stream, and every field the matcher
/// sets agrees with the event body.
fn matches(m: &EventMatcher, e: &Event) -> bool {
    let field = |want: &Option<String>, key: &str| agrees(want, e.body.get(key));
    e.stream == m.stream
        && field(&m.method, "method")
        && field(&m.url, "url")
        && m.locator.as_ref().map_or(true, |l| mentions(&e.body, l))
}

/// An unset expectation agrees with anything; a set one needs an equal value.
fn agrees(want: &Option<String>, found: Option<&Value>) -> bool {
    want.as_deref()
        .map_or(true, |w| found.and_then(Value::as_str) == Some(w))
}

/// Whether a body mentions a node the locator describes: any object with a
/// `role`, anywhere in it, whose role, name and id (`id`, or `node` in an
/// action record) agree. A `within` must agree with a node around it: one
/// whose `children` hold it, or one in its `ancestors` (an action record
/// lists its target's, nearest first). An action's own `locator` says how a
/// test found the node, not what it reached, and its `ancestors` are not
/// what it reached either, so neither is searched.
fn mentions(body: &Value, l: &Locator) -> bool {
    search(body, l, &[])
}

type Obj = serde_json::Map<String, Value>;

/// `around` holds the nodes enclosing `v` in the body, nearest first.
fn search(v: &Value, l: &Locator, around: &[&Obj]) -> bool {
    match v {
        Value::Object(obj) => {
            let is_node = obj.get("role").is_some_and(Value::is_string);
            if is_node && describes(obj, l) {
                let listed = obj.get("ancestors").and_then(Value::as_array);
                let chain: Vec<&Obj> = around
                    .iter()
                    .copied()
                    .chain(listed.into_iter().flatten().filter_map(Value::as_object))
                    .collect();
                if inside(l.within.as_deref(), &chain) {
                    return true;
                }
            }
            let mut inner = Vec::with_capacity(around.len() + 1);
            inner.push(obj);
            inner.extend_from_slice(around);
            obj.iter().any(|(key, v)| match key.as_str() {
                "locator" | "ancestors" => false,
                "children" if is_node => search(v, l, &inner),
                _ => search(v, l, around),
            })
        }
        Value::Array(items) => items.iter().any(|v| search(v, l, around)),
        _ => false,
    }
}

/// Whether a node object's role, name and id agree with the locator's.
fn describes(obj: &Obj, l: &Locator) -> bool {
    let id = obj.get("id").or_else(|| obj.get("node"));
    obj.get("role").is_some_and(Value::is_string)
        && agrees(&l.role, obj.get("role"))
        && l.name.as_deref().map_or(true, |want| {
            obj.get("name")
                .and_then(Value::as_str)
                .is_some_and(|name| normalize(name) == normalize(want))
        })
        && agrees(&l.handle, id)
}

/// Whitespace collapsed, as the resolver compares names.
fn normalize(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Whether some node in `chain` (nearest first) agrees with `within`, with
/// its own `within` agreeing further out: what `within` means to the
/// resolver (`plumb_semantic::resolve`), kept in step with it. Action
/// records written before they listed ancestors match no `within`.
fn inside(within: Option<&Locator>, chain: &[&Obj]) -> bool {
    let Some(w) = within else { return true };
    (0..chain.len()).any(|i| describes(chain[i], w) && inside(w.within.as_deref(), &chain[i + 1..]))
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::fake::{self, by_role_name, node, page, FakePage, FakeTimeline};
    use crate::ActConfig;
    use plumb_protocol::{
        protocol::{ErrorKind, EventMatcher, HistoryPredicate, Locator, Outcome, StateExpectation},
        timeline::Stream,
    };
    use serde_json::json;

    fn actor<'a>(p: &'a FakePage, t: &'a FakeTimeline) -> Actor<'a> {
        Actor {
            browser: p,
            tree: p,
            timeline: t,
            resolve: fake::resolve,
            config: ActConfig {
                idle_ceiling: Duration::from_millis(50),
                max_attempts: 3,
            },
        }
    }

    fn expect(locator: Locator, expect: StateExpectation) -> AssertStateParams {
        AssertStateParams {
            session: "s1".into(),
            locator,
            expect,
        }
    }

    fn checkout_page() -> FakePage {
        let mut total = node("t1", "textbox", "Total", (0.0, 0.0, 100.0, 20.0));
        total.value = Some("£42".into());
        let mut pay = node("b1", "button", "Pay", (0.0, 40.0, 80.0, 30.0));
        pay.states = vec!["disabled".into()];
        FakePage::new(page(vec![total, pay]))
    }

    async fn check(p: &FakePage, params: AssertStateParams) -> ActResult<AssertResult> {
        let t = FakeTimeline::default();
        actor(p, &t).assert_state(&params).await
    }

    #[tokio::test]
    async fn a_matching_state_passes_after_one_read() {
        let p = checkout_page();
        let r = check(
            &p,
            expect(
                by_role_name("textbox", "Total"),
                StateExpectation {
                    visible: Some(true),
                    enabled: Some(true),
                    value: Some("£42".into()),
                    name: Some("Total".into()),
                },
            ),
        )
        .await
        .unwrap();
        assert_eq!(r.outcome, Outcome::Pass, "{}", r.detail);
        assert_eq!(p.state.lock().unwrap().snapshots, 1);
        assert!(p.inputs().is_empty());
    }

    #[tokio::test]
    async fn a_mismatch_fails_and_says_what_differed() {
        let p = checkout_page();
        let r = check(
            &p,
            expect(
                by_role_name("button", "Pay"),
                StateExpectation {
                    enabled: Some(true),
                    ..StateExpectation::default()
                },
            ),
        )
        .await
        .unwrap();
        assert_eq!(r.outcome, Outcome::Fail);
        assert!(r.detail.contains("enabled"), "{}", r.detail);
        assert!(r.detail.contains("disabled"), "{}", r.detail);
    }

    #[tokio::test]
    async fn a_wrong_value_fails_naming_both_values() {
        let p = checkout_page();
        let r = check(
            &p,
            expect(
                by_role_name("textbox", "Total"),
                StateExpectation {
                    value: Some("£40".into()),
                    ..StateExpectation::default()
                },
            ),
        )
        .await
        .unwrap();
        assert_eq!(r.outcome, Outcome::Fail);
        assert!(
            r.detail.contains("£40") && r.detail.contains("£42"),
            "{}",
            r.detail
        );
    }

    #[tokio::test]
    async fn an_absent_node_passes_an_expectation_of_not_visible() {
        let p = checkout_page();
        let r = check(
            &p,
            expect(
                by_role_name("alert", "Card declined"),
                StateExpectation {
                    visible: Some(false),
                    ..StateExpectation::default()
                },
            ),
        )
        .await
        .unwrap();
        assert_eq!(r.outcome, Outcome::Pass, "{}", r.detail);
    }

    #[tokio::test]
    async fn an_absent_node_fails_any_other_expectation() {
        let p = checkout_page();
        let r = check(
            &p,
            expect(
                by_role_name("alert", "Card declined"),
                StateExpectation {
                    visible: Some(true),
                    ..StateExpectation::default()
                },
            ),
        )
        .await
        .unwrap();
        assert_eq!(r.outcome, Outcome::Fail);
        assert!(r.detail.contains("Card declined"), "{}", r.detail);
    }

    #[tokio::test]
    async fn an_ambiguous_locator_is_an_error_not_a_verdict() {
        let p = FakePage::new(page(vec![
            node("b1", "button", "Pay", (0.0, 0.0, 10.0, 10.0)),
            node("b2", "button", "Pay", (20.0, 0.0, 10.0, 10.0)),
        ]));
        let err = check(
            &p,
            expect(by_role_name("button", "Pay"), StateExpectation::default()),
        )
        .await
        .unwrap_err();
        assert_eq!(err.data.kind, ErrorKind::Ambiguous);
        assert_eq!(err.data.candidates.len(), 2);
    }

    fn history(
        predicate: HistoryPredicate,
        subject: EventMatcher,
        other: Option<EventMatcher>,
    ) -> AssertHistoryParams {
        AssertHistoryParams {
            session: "s1".into(),
            predicate,
            subject,
            other,
        }
    }

    fn on(stream: Stream) -> EventMatcher {
        EventMatcher {
            stream,
            locator: None,
            method: None,
            url: None,
            process: None,
            kind: None,
            phase: None,
            path: None,
            job: None,
            database: None,
        }
    }

    fn checkout_run() -> FakeTimeline {
        FakeTimeline::with(vec![
            (
                Stream::Action,
                json!({"intent": "tap", "locator": {"role": "button", "name": "Pay"},
                       "node": "b1", "role": "button", "name": "Pay"}),
            ),
            (
                Stream::Network,
                json!({"method": "POST", "url": "/api/pay", "status": 200}),
            ),
            (
                Stream::Tree,
                json!({"diff": {"from_version": 1, "to_version": 2, "ops": [
                    {"op": "add", "parent": "root", "index": 0, "node":
                        {"id": "a1", "role": "alert", "name": "Paid", "states": [], "actions": [],
                         "bounds": {"x": 0, "y": 0, "width": 10, "height": 10}, "children": []}}
                ]}}),
            ),
        ])
    }

    #[test]
    fn once_passes_for_a_single_matching_action() {
        let mut tap = on(Stream::Action);
        tap.locator = Some(by_role_name("button", "Pay"));
        let r = assert_history(
            &checkout_run(),
            "r1",
            &history(HistoryPredicate::Once, tap, None),
        )
        .unwrap();
        assert_eq!(r.outcome, Outcome::Pass, "{}", r.detail);
        assert_eq!(r.events, Some(vec![0]));
    }

    #[test]
    fn never_fails_when_an_alert_appeared_and_cites_the_event() {
        let mut alert = on(Stream::Tree);
        alert.locator = Some(Locator {
            role: Some("alert".into()),
            ..Locator::default()
        });
        let r = assert_history(
            &checkout_run(),
            "r1",
            &history(HistoryPredicate::Never, alert, None),
        )
        .unwrap();
        assert_eq!(r.outcome, Outcome::Fail);
        assert_eq!(r.events, Some(vec![2]));
    }

    #[test]
    fn network_matchers_use_method_and_url() {
        let mut get = on(Stream::Network);
        get.method = Some("GET".into());
        get.url = Some("/api/pay".into());
        let r = assert_history(
            &checkout_run(),
            "r1",
            &history(HistoryPredicate::Never, get, None),
        )
        .unwrap();
        assert_eq!(r.outcome, Outcome::Pass, "{}", r.detail);

        let mut post = on(Stream::Network);
        post.method = Some("POST".into());
        let r = assert_history(
            &checkout_run(),
            "r1",
            &history(HistoryPredicate::Once, post, None),
        )
        .unwrap();
        assert_eq!(r.outcome, Outcome::Pass, "{}", r.detail);
    }

    #[test]
    fn before_compares_the_first_of_each() {
        let r = assert_history(
            &checkout_run(),
            "r1",
            &history(
                HistoryPredicate::Before,
                on(Stream::Action),
                Some(on(Stream::Network)),
            ),
        )
        .unwrap();
        assert_eq!(r.outcome, Outcome::Pass, "{}", r.detail);

        let r = assert_history(
            &checkout_run(),
            "r1",
            &history(
                HistoryPredicate::Before,
                on(Stream::Network),
                Some(on(Stream::Action)),
            ),
        )
        .unwrap();
        assert_eq!(r.outcome, Outcome::Fail);
    }

    #[test]
    fn before_without_another_matcher_is_invalid_params() {
        let err = assert_history(
            &checkout_run(),
            "r1",
            &history(HistoryPredicate::Before, on(Stream::Action), None),
        )
        .unwrap_err();
        assert_eq!(err.data.kind, ErrorKind::InvalidParams);
    }

    fn tapped_by_handle_within_a_dialog() -> FakeTimeline {
        FakeTimeline::with(vec![(
            Stream::Action,
            json!({
                "intent": "tap",
                "locator": {"handle": "b1", "within": {"role": "dialog"}},
                "node": "b1", "role": "button", "name": "Pay"
            }),
        )])
    }

    #[test]
    fn actions_match_on_the_node_they_reached_not_how_it_was_found() {
        let run = tapped_by_handle_within_a_dialog();
        let mut by_name = on(Stream::Action);
        by_name.locator = Some(by_role_name("button", "Pay"));
        let r =
            assert_history(&run, "r1", &history(HistoryPredicate::Once, by_name, None)).unwrap();
        assert_eq!(r.outcome, Outcome::Pass, "{}", r.detail);

        let mut by_handle = on(Stream::Action);
        by_handle.locator = Some(Locator {
            handle: Some("b1".into()),
            ..Locator::default()
        });
        let r = assert_history(
            &checkout_run_with_node_names(),
            "r1",
            &history(HistoryPredicate::Once, by_handle, None),
        )
        .unwrap();
        assert_eq!(r.outcome, Outcome::Pass, "{}", r.detail);
    }

    #[test]
    fn the_locator_used_is_not_mistaken_for_a_node_tapped() {
        let mut dialog = on(Stream::Action);
        dialog.locator = Some(Locator {
            role: Some("dialog".into()),
            ..Locator::default()
        });
        let r = assert_history(
            &tapped_by_handle_within_a_dialog(),
            "r1",
            &history(HistoryPredicate::Never, dialog, None),
        )
        .unwrap();
        assert_eq!(r.outcome, Outcome::Pass, "{}", r.detail);
    }

    /// Button "a" tapped in the Runs list of the Live view.
    fn tapped_in_runs() -> FakeTimeline {
        FakeTimeline::with(vec![(
            Stream::Action,
            json!({
                "intent": "tap",
                "locator": {"role": "button", "name": "a"},
                "node": "b1", "role": "button", "name": "a",
                "ancestors": [
                    {"node": "l1", "role": "list", "name": "Runs"},
                    {"node": "m1", "role": "main", "name": "Live view"},
                    {"node": "root", "role": "document", "name": ""}
                ]
            }),
        )])
    }

    fn within(inner: Locator, outer: Locator) -> Locator {
        Locator {
            within: Some(Box::new(outer)),
            ..inner
        }
    }

    fn tapped(locator: Locator, predicate: HistoryPredicate) -> Outcome {
        let mut m = on(Stream::Action);
        m.locator = Some(locator);
        assert_history(&tapped_in_runs(), "r1", &history(predicate, m, None))
            .unwrap()
            .outcome
    }

    #[test]
    fn a_within_locator_matches_an_action_inside_that_ancestor() {
        let runs = by_role_name("list", "Runs");
        let in_runs = within(by_role_name("button", "a"), runs.clone());
        assert_eq!(tapped(in_runs, HistoryPredicate::Once), Outcome::Pass);

        // Nested withins match ancestors further out, in order.
        let main = by_role_name("main", "Live view");
        let nested = within(by_role_name("button", "a"), within(runs, main));
        assert_eq!(tapped(nested, HistoryPredicate::Once), Outcome::Pass);
    }

    #[test]
    fn a_within_locator_does_not_match_outside_that_ancestor() {
        let events = by_role_name("table", "Events");
        let in_events = within(by_role_name("button", "a"), events);
        assert_eq!(tapped(in_events, HistoryPredicate::Never), Outcome::Pass);

        // Order matters: the main is around the list, not inside it.
        let upside_down = within(
            by_role_name("button", "a"),
            within(
                by_role_name("main", "Live view"),
                by_role_name("list", "Runs"),
            ),
        );
        assert_eq!(tapped(upside_down, HistoryPredicate::Never), Outcome::Pass);
    }

    #[test]
    fn an_actions_ancestors_are_not_mistaken_for_nodes_tapped() {
        let runs = by_role_name("list", "Runs");
        assert_eq!(tapped(runs, HistoryPredicate::Never), Outcome::Pass);
    }

    #[test]
    fn within_on_anything_but_actions_is_invalid_params() {
        // A diff names an added node's parent only by id, so what is around
        // it cannot be told from the event alone.
        let mut m = on(Stream::Tree);
        m.locator = Some(within(
            by_role_name("alert", "Declined"),
            by_role_name("dialog", "Payment"),
        ));
        let err = assert_history(
            &tapped_in_runs(),
            "r1",
            &history(HistoryPredicate::Never, m, None),
        )
        .unwrap_err();
        assert_eq!(err.data.kind, ErrorKind::InvalidParams);
        assert!(err.message.contains("within"), "{}", err.message);
    }

    #[test]
    fn names_compare_with_whitespace_collapsed_as_the_resolver_does() {
        let runs = by_role_name("list", "  Runs ");
        let in_runs = within(by_role_name("button", "a\n"), runs);
        assert_eq!(tapped(in_runs, HistoryPredicate::Once), Outcome::Pass);
    }

    fn checkout_run_with_node_names() -> FakeTimeline {
        FakeTimeline::with(vec![(
            Stream::Action,
            json!({"intent": "tap", "locator": {"role": "button", "name": "Pay"},
                   "node": "b1", "role": "button", "name": "Pay"}),
        )])
    }
}
