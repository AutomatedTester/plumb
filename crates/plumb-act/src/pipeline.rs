//! The input pipeline: resolve, check, scroll into view, aim, move, press
//! on an unchanged tree, confirm, settle, diff.

use plumb_protocol::{
    protocol::{ActPerformParams, ActPerformResult},
    tool::ToolError,
};

use crate::{ActResult, Actor};

pub(crate) async fn perform(
    _actor: &Actor<'_>,
    _params: &ActPerformParams,
) -> ActResult<ActPerformResult> {
    Err(ToolError::NotImplemented("act.perform").into())
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::fake::{self, by_role_name, node, page, FakePage, FakeTimeline};
    use crate::ActConfig;
    use plumb_protocol::{
        protocol::{ErrorKind, Intent, Locator, Method, Node, Outcome, ProbeMessage, TreeOp},
        timeline::Stream,
    };
    use serde_json::{json, Value};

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

    fn act(intent: Intent, locator: Locator) -> ActPerformParams {
        ActPerformParams {
            session: "s1".into(),
            intent,
            locator,
            text: None,
        }
    }

    fn tap(role: &str, name: &str) -> ActPerformParams {
        act(Intent::Tap, by_role_name(role, name))
    }

    /// A Pay button at (100, 100), 80 by 30: its centre is (140, 115).
    fn pay() -> Node {
        node("b1", "button", "Pay", (100.0, 100.0, 80.0, 30.0))
    }

    /// Where each pointer move in the inputs went.
    fn moves(p: &FakePage) -> Vec<(f64, f64)> {
        p.inputs()
            .iter()
            .flat_map(|payload| payload.as_array().cloned().unwrap_or_default())
            .flat_map(|s| s["actions"].as_array().cloned().unwrap_or_default())
            .filter(|a| a["type"] == "pointerMove")
            .map(|a| (a["x"].as_f64().unwrap(), a["y"].as_f64().unwrap()))
            .collect()
    }

    fn kinds(p: &FakePage) -> Vec<String> {
        p.primitive_kinds()
    }

    #[tokio::test]
    async fn tap_presses_the_centre_and_replies_with_the_diff() {
        let p = FakePage::new(page(vec![pay()]));
        let t = FakeTimeline::default();
        p.skip_input(); // the move
        p.on_input(|s| {
            let mut paying = pay();
            paying.name = "Paying".into();
            paying.states = vec!["disabled".into()];
            s.rerender(page(vec![paying]));
        });

        let r = actor(&p, &t).perform(&tap("button", "Pay")).await.unwrap();

        assert_eq!(r.outcome, Outcome::Pass);
        assert_eq!(r.received_by, "b1");
        assert_eq!(kinds(&p), ["pointerMove", "pointerDown", "pointerUp"]);
        assert_eq!(moves(&p), [(140.0, 115.0)]);
        assert_eq!((r.diff.from_version, r.diff.to_version), (1, 2));
        assert!(matches!(&r.diff.ops[..], [TreeOp::Change { id, .. }] if id == "b1"));
    }

    #[tokio::test]
    async fn every_action_is_recorded_with_its_tree_diff() {
        let p = FakePage::new(page(vec![pay()]));
        let t = FakeTimeline::default();
        actor(&p, &t).perform(&tap("button", "Pay")).await.unwrap();

        let events = t.events.lock().unwrap().clone();
        assert_eq!(t.streams(), [Stream::Action, Stream::Tree]);
        assert_eq!(events[0].body["intent"], "tap");
        assert_eq!(
            events[0].body["locator"],
            json!({"role": "button", "name": "Pay"})
        );
        assert_eq!(events[0].body["node"], "b1");
        assert_eq!(events[1].cause.as_deref(), Some("0"));
        assert!(events[1].body["diff"].is_object());
    }

    #[tokio::test]
    async fn nothing_matching_is_not_found_and_points_at_the_tree() {
        let p = FakePage::new(page(vec![pay()]));
        let t = FakeTimeline::default();
        let err = actor(&p, &t)
            .perform(&tap("button", "Cancel"))
            .await
            .unwrap_err();
        assert_eq!(err.data.kind, ErrorKind::NotFound);
        assert!(err.message.contains("Cancel"), "{}", err.message);
        assert_eq!(err.data.next[0].method, Method::TreeGet);
        assert!(p.inputs().is_empty());
    }

    #[tokio::test]
    async fn two_matches_is_ambiguous_with_candidates() {
        let other = node("b2", "button", "Pay", (300.0, 100.0, 80.0, 30.0));
        let p = FakePage::new(page(vec![pay(), other]));
        let t = FakeTimeline::default();
        let err = actor(&p, &t)
            .perform(&tap("button", "Pay"))
            .await
            .unwrap_err();
        assert_eq!(err.data.kind, ErrorKind::Ambiguous);
        let ids: Vec<_> = err
            .data
            .candidates
            .iter()
            .map(|c| c.node.as_str())
            .collect();
        assert_eq!(ids, ["b1", "b2"]);
        assert!(p.inputs().is_empty());
    }

    #[tokio::test]
    async fn a_disabled_node_is_not_actionable_and_nothing_is_pressed() {
        let mut b = pay();
        b.states = vec!["disabled".into()];
        let p = FakePage::new(page(vec![b]));
        let t = FakeTimeline::default();
        let err = actor(&p, &t)
            .perform(&tap("button", "Pay"))
            .await
            .unwrap_err();
        assert_eq!(err.data.kind, ErrorKind::NotActionable);
        assert!(err.message.contains("disabled"), "{}", err.message);
        assert!(p.inputs().is_empty());
    }

    #[tokio::test]
    async fn a_hidden_or_empty_node_is_not_actionable() {
        let mut hidden = pay();
        hidden.states = vec!["hidden".into()];
        let mut empty = pay();
        empty.bounds.width = 0.0;
        for b in [hidden, empty] {
            let p = FakePage::new(page(vec![b]));
            let t = FakeTimeline::default();
            let err = actor(&p, &t)
                .perform(&tap("button", "Pay"))
                .await
                .unwrap_err();
            assert_eq!(err.data.kind, ErrorKind::NotActionable);
            assert!(err.message.contains("not visible"), "{}", err.message);
        }
    }

    #[tokio::test]
    async fn tapping_needs_the_press_action() {
        let p = FakePage::new(page(vec![node(
            "h1",
            "heading",
            "Total",
            (0.0, 0.0, 100.0, 20.0),
        )]));
        let t = FakeTimeline::default();
        let err = actor(&p, &t)
            .perform(&tap("heading", "Total"))
            .await
            .unwrap_err();
        assert_eq!(err.data.kind, ErrorKind::NotActionable);
        assert!(err.message.contains("press"), "{}", err.message);
    }

    #[tokio::test]
    async fn a_covering_overlay_is_named_and_nothing_is_pressed() {
        let overlay = node("o1", "dialog", "Cookies", (0.0, 0.0, 800.0, 600.0));
        let p = FakePage::new(page(vec![pay(), overlay]));
        let t = FakeTimeline::default();
        let err = actor(&p, &t)
            .perform(&tap("button", "Pay"))
            .await
            .unwrap_err();
        assert_eq!(err.data.kind, ErrorKind::NotActionable);
        assert!(
            err.message.contains("dialog \"Cookies\""),
            "{}",
            err.message
        );
        assert!(p.inputs().is_empty());
    }

    #[tokio::test]
    async fn a_partly_covered_node_is_pressed_where_it_shows() {
        // A banner covers the right two thirds of the button, centre included.
        let banner = node("o1", "banner", "Sale", (125.0, 0.0, 675.0, 600.0));
        let p = FakePage::new(page(vec![pay(), banner]));
        let t = FakeTimeline::default();
        let r = actor(&p, &t).perform(&tap("button", "Pay")).await.unwrap();
        assert_eq!(r.received_by, "b1");
        let (x, y) = moves(&p)[0];
        assert!(
            (100.0..125.0).contains(&x) && (100.0..130.0).contains(&y),
            "{x},{y}"
        );
    }

    #[tokio::test]
    async fn a_hit_on_a_child_of_the_target_counts_as_the_target() {
        let mut b = pay();
        b.children = vec![node("i1", "img", "card", (130.0, 105.0, 20.0, 20.0))];
        let p = FakePage::new(page(vec![b]));
        let t = FakeTimeline::default();
        let r = actor(&p, &t).perform(&tap("button", "Pay")).await.unwrap();
        assert_eq!(r.received_by, "b1");
        assert_eq!(moves(&p), [(140.0, 115.0)]);
    }

    #[tokio::test]
    async fn an_offscreen_node_is_scrolled_into_view_and_resolved_again() {
        let mut low = pay();
        low.bounds.y = 900.0;
        let p = FakePage::new(page(vec![low]));
        let t = FakeTimeline::default();
        p.on_input(|s| {
            // The scroll lands: the button is now on screen, re-rendered.
            let mut b = pay();
            b.id = "b1-again".into();
            b.bounds.y = 285.0;
            s.rerender(page(vec![b]));
        });

        let r = actor(&p, &t).perform(&tap("button", "Pay")).await.unwrap();

        assert_eq!(
            kinds(&p),
            ["scroll", "pointerMove", "pointerDown", "pointerUp"]
        );
        let scroll: Value = p.inputs()[0][0]["actions"][0].clone();
        assert!(scroll["deltaY"].as_f64().unwrap() > 0.0, "{scroll}");
        assert_eq!(r.received_by, "b1-again");
        assert_eq!(moves(&p), [(140.0, 300.0)]);
    }

    #[tokio::test]
    async fn a_tree_change_between_aim_and_press_aims_again() {
        let p = FakePage::new(page(vec![pay()]));
        let t = FakeTimeline::default();
        p.on_snapshot(|_| {}); // the first look
        p.on_snapshot(|s| {
            // After the move, the button has moved.
            let mut b = pay();
            b.bounds.x = 400.0;
            s.rerender(page(vec![b]));
        });

        let r = actor(&p, &t).perform(&tap("button", "Pay")).await.unwrap();

        assert_eq!(r.outcome, Outcome::Pass);
        assert_eq!(
            kinds(&p),
            ["pointerMove", "pointerMove", "pointerDown", "pointerUp"]
        );
        assert_eq!(moves(&p), [(140.0, 115.0), (440.0, 115.0)]);
    }

    #[tokio::test]
    async fn a_target_that_never_holds_still_is_not_actionable() {
        let p = FakePage::new(page(vec![pay()]));
        let t = FakeTimeline::default();
        for _ in 0..20 {
            p.on_snapshot(|s| {
                let root = s.root.clone();
                s.rerender(root);
            });
        }
        let err = actor(&p, &t)
            .perform(&tap("button", "Pay"))
            .await
            .unwrap_err();
        assert_eq!(err.data.kind, ErrorKind::NotActionable);
        assert!(err.message.contains("3 attempts"), "{}", err.message);
        assert!(!kinds(&p).contains(&"pointerDown".to_string()));
    }

    #[tokio::test]
    async fn type_focuses_the_field_then_types_each_character() {
        let field = node("t1", "textbox", "Card number", (100.0, 100.0, 200.0, 30.0));
        let p = FakePage::new(page(vec![field]));
        let t = FakeTimeline::default();
        let mut params = act(Intent::Type, by_role_name("textbox", "Card number"));
        params.text = Some("42".into());

        let r = actor(&p, &t).perform(&params).await.unwrap();

        assert_eq!(r.received_by, "t1");
        assert_eq!(
            kinds(&p),
            [
                "pointerMove",
                "pointerDown",
                "pointerUp",
                "keyDown",
                "keyUp",
                "keyDown",
                "keyUp"
            ]
        );
        let keys: Vec<Value> = p.inputs()[2][0]["actions"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|a| a["type"] == "keyDown")
            .map(|a| a["value"].clone())
            .collect();
        assert_eq!(keys, [json!("4"), json!("2")]);
    }

    #[tokio::test]
    async fn type_without_text_is_invalid_params() {
        let field = node("t1", "textbox", "Card number", (100.0, 100.0, 200.0, 30.0));
        let p = FakePage::new(page(vec![field]));
        let t = FakeTimeline::default();
        let err = actor(&p, &t)
            .perform(&act(Intent::Type, by_role_name("textbox", "Card number")))
            .await
            .unwrap_err();
        assert_eq!(err.data.kind, ErrorKind::InvalidParams);
    }

    #[tokio::test]
    async fn an_app_still_busy_at_the_ceiling_fails_not_idle() {
        let p = FakePage::new(page(vec![pay()]));
        let t = FakeTimeline::default();
        p.state.lock().unwrap().stuck = Some(vec!["fetch POST /api/pay".into()]);
        let err = actor(&p, &t)
            .perform(&tap("button", "Pay"))
            .await
            .unwrap_err();
        assert_eq!(err.data.kind, ErrorKind::NotIdle);
        assert!(
            err.message.contains("fetch POST /api/pay"),
            "{}",
            err.message
        );
    }

    #[tokio::test]
    async fn hover_only_moves_the_pointer() {
        let p = FakePage::new(page(vec![pay()]));
        let t = FakeTimeline::default();
        let r = actor(&p, &t)
            .perform(&act(Intent::Hover, by_role_name("button", "Pay")))
            .await
            .unwrap();
        assert_eq!(r.outcome, Outcome::Pass);
        assert_eq!(kinds(&p), ["pointerMove"]);
    }

    #[tokio::test]
    async fn scroll_on_a_node_in_view_sends_nothing() {
        let p = FakePage::new(page(vec![pay()]));
        let t = FakeTimeline::default();
        let r = actor(&p, &t)
            .perform(&act(Intent::Scroll, by_role_name("button", "Pay")))
            .await
            .unwrap();
        assert_eq!(r.outcome, Outcome::Pass);
        assert!(p.inputs().is_empty());
    }

    #[tokio::test]
    async fn choose_presses_the_option() {
        let p = FakePage::new(page(vec![node(
            "o1",
            "option",
            "Visa",
            (100.0, 100.0, 80.0, 20.0),
        )]));
        let t = FakeTimeline::default();
        let r = actor(&p, &t)
            .perform(&act(Intent::Choose, by_role_name("option", "Visa")))
            .await
            .unwrap();
        assert_eq!(r.received_by, "o1");
        assert_eq!(kinds(&p), ["pointerMove", "pointerDown", "pointerUp"]);
    }

    #[tokio::test]
    async fn probe_messages_left_over_from_before_do_not_end_the_wait_early() {
        let p = FakePage::new(page(vec![pay()]));
        let t = FakeTimeline::default();
        // A timer fired while nobody was acting: busy, then idle at v1.
        p.state.lock().unwrap().messages.extend([
            ProbeMessage::Busy {
                reasons: vec!["timer 10ms".into()],
            },
            ProbeMessage::Idle { version: 1 },
        ]);
        p.skip_input();
        p.on_input(|s| {
            let root = page(vec![]);
            s.rerender(root);
        });
        let r = actor(&p, &t).perform(&tap("button", "Pay")).await.unwrap();
        assert_eq!(r.diff.ops, vec![TreeOp::Remove { id: "b1".into() }]);
    }
}
