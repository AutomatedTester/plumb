//! State assertions read the settled tree once; history assertions ask the
//! timeline. Neither retries.

use plumb_protocol::{
    protocol::{AssertHistoryParams, AssertResult, AssertStateParams},
    tool::ToolError,
};
use plumb_timeline::TimelineReader;

use crate::{ActResult, Actor};

pub(crate) async fn assert_state(
    _actor: &Actor<'_>,
    _params: &AssertStateParams,
) -> ActResult<AssertResult> {
    Err(ToolError::NotImplemented("assert.state").into())
}

/// Evaluates a history predicate over one run's timeline.
pub fn assert_history(
    _timeline: &dyn TimelineReader,
    _run: &str,
    _params: &AssertHistoryParams,
) -> ActResult<AssertResult> {
    Err(ToolError::NotImplemented("assert.history").into())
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
        }
    }

    fn checkout_run() -> FakeTimeline {
        FakeTimeline::with(vec![
            (
                Stream::Action,
                json!({"intent": "tap", "locator": {"role": "button", "name": "Pay"}, "node": "b1"}),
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
}
