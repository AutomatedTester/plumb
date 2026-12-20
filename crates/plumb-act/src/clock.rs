#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::{page, FakeClock, FakePage, FakeTimeline};
    use plumb_protocol::{
        protocol::{ClockTarget, ErrorKind},
        timeline::{AdvanceReason, ClockBody, ClockMode, Stream},
    };
    use serde_json::json;

    const START: f64 = 946_684_800_000.0;
    const SHORT: Duration = Duration::from_millis(50);

    fn page_with_timers(due: &[f64]) -> FakePage {
        let p = FakePage::new(page(vec![]));
        p.state.lock().unwrap().clock = Some(FakeClock {
            now_ms: START,
            due: due.iter().map(|d| START + d).collect(),
            ..FakeClock::default()
        });
        p
    }

    fn by_ms(ms: f64) -> ClockAdvanceParams {
        ClockAdvanceParams {
            session: "s1".into(),
            ms: Some(ms),
            to: None,
        }
    }

    fn clock_events(t: &FakeTimeline) -> Vec<ClockBody> {
        t.events
            .lock()
            .unwrap()
            .iter()
            .filter(|e| e.stream == Stream::Clock)
            .map(|e| serde_json::from_value(e.body.clone()).unwrap())
            .collect()
    }

    #[tokio::test]
    async fn advancing_by_a_duration_runs_what_fell_due_settles_and_records_it() {
        let p = page_with_timers(&[100.0, 30_000.0, 60_000.0]);
        let t = FakeTimeline::default();
        let clock = VirtualClock::new(START, 0);
        let r = clock.advance(&p, &t, &by_ms(30_000.0), SHORT).await.unwrap();
        assert_eq!(
            p.probe_calls(),
            vec![json!({"type": "clock.advance", "to_ms": START + 30_000.0})]
        );
        assert_eq!(
            r,
            ClockAdvanceResult {
                from: 0,
                to: 30_000_000_000,
                fired: 2,
                wall_ms: START + 30_000.0,
                pending: 1,
                next_due: Some(60_000_000_000),
            }
        );
        assert_eq!(clock.now_ms(), START + 30_000.0);
        assert_eq!(
            clock_events(&t),
            vec![ClockBody::Advance {
                from: 0,
                to: 30_000_000_000,
                reason: AdvanceReason::Duration,
                fired: 2,
            }]
        );
        // The probe's messages were all read: the advance settled.
        assert!(p.state.lock().unwrap().messages.is_empty());
    }

    #[tokio::test]
    async fn advancing_to_the_next_timer_reads_when_it_is_due() {
        let p = page_with_timers(&[250.0, 900.0]);
        let t = FakeTimeline::default();
        let clock = VirtualClock::new(START, 0);
        let params = ClockAdvanceParams {
            session: "s1".into(),
            ms: None,
            to: Some(ClockTarget::NextTimer),
        };
        let r = clock.advance(&p, &t, &params, SHORT).await.unwrap();
        assert_eq!(p.probe_calls()[0], json!({"type": "clock.now"}));
        assert_eq!(
            p.probe_calls()[1],
            json!({"type": "clock.advance", "to_ms": START + 250.0})
        );
        assert_eq!((r.to, r.fired), (250_000_000, 1));
        assert!(matches!(
            clock_events(&t)[0],
            ClockBody::Advance {
                reason: AdvanceReason::NextTimer,
                ..
            }
        ));
    }

    #[tokio::test]
    async fn advancing_to_the_next_timer_with_none_pending_leaves_the_clock_where_it_is() {
        let p = page_with_timers(&[]);
        let t = FakeTimeline::default();
        let clock = VirtualClock::new(START, 0);
        let params = ClockAdvanceParams {
            session: "s1".into(),
            ms: None,
            to: Some(ClockTarget::NextTimer),
        };
        let r = clock.advance(&p, &t, &params, SHORT).await.unwrap();
        assert_eq!((r.from, r.to, r.fired, r.next_due), (0, 0, 0, None));
    }

    #[tokio::test]
    async fn exactly_one_non_negative_target_is_accepted() {
        let p = page_with_timers(&[]);
        let t = FakeTimeline::default();
        let clock = VirtualClock::new(START, 0);
        for params in [
            ClockAdvanceParams {
                session: "s1".into(),
                ms: Some(1.0),
                to: Some(ClockTarget::NextTimer),
            },
            ClockAdvanceParams {
                session: "s1".into(),
                ms: None,
                to: None,
            },
            by_ms(-1.0),
            by_ms(f64::INFINITY),
        ] {
            let err = clock.advance(&p, &t, &params, SHORT).await.unwrap_err();
            assert_eq!(err.data.kind, ErrorKind::InvalidParams, "{params:?}");
        }
        assert!(p.probe_calls().is_empty());
    }

    #[tokio::test]
    async fn work_the_timers_start_is_waited_for() {
        let p = page_with_timers(&[10.0]);
        p.state.lock().unwrap().clock.as_mut().unwrap().after_advance =
            Some(vec!["fetch GET /api/runs".into()]);
        p.state.lock().unwrap().stuck = Some(vec!["fetch GET /api/runs".into()]);
        let t = FakeTimeline::default();
        let clock = VirtualClock::new(START, 0);
        let err = clock.advance(&p, &t, &by_ms(10.0), SHORT).await.unwrap_err();
        assert_eq!(err.data.kind, ErrorKind::NotIdle);
        assert!(err.message.contains("fetch GET /api/runs"), "{}", err.message);
    }

    #[tokio::test]
    async fn a_probe_without_a_clock_is_a_tool_error() {
        let p = FakePage::new(page(vec![]));
        let t = FakeTimeline::default();
        let clock = VirtualClock::new(START, 0);
        let err = clock.advance(&p, &t, &by_ms(10.0), SHORT).await.unwrap_err();
        assert_eq!(err.data.kind, ErrorKind::ToolError);
        let err = clock.now(&p).await.unwrap_err();
        assert_eq!(err.data.kind, ErrorKind::ToolError);
    }

    #[tokio::test]
    async fn escaped_time_sources_are_recorded_and_declared() {
        let p = page_with_timers(&[10.0]);
        p.state.lock().unwrap().clock.as_mut().unwrap().escaped =
            vec![("Worker".into(), Some("/worker.js".into()))];
        let t = FakeTimeline::default();
        let clock = VirtualClock::new(START, 0);
        clock.advance(&p, &t, &by_ms(10.0), SHORT).await.unwrap();
        assert_eq!(
            clock_events(&t)[0],
            ClockBody::Escaped {
                api: "Worker".into(),
                detail: Some("/worker.js".into()),
            }
        );
        assert_eq!(t.declared(), vec!["clock: Worker".to_string()]);
    }

    #[tokio::test]
    async fn now_reads_the_page_clock_on_the_run_clock() {
        let p = page_with_timers(&[1500.0]);
        let clock = VirtualClock::new(START, 0);
        assert_eq!(
            clock.now(&p).await.unwrap(),
            ClockState {
                mode: ClockMode::Virtual,
                t: 0,
                wall_ms: START,
                pending: 1,
                next_due: Some(1_500_000_000),
            }
        );
    }

    #[test]
    fn the_probe_starts_where_the_clock_is_with_the_seed() {
        let clock = VirtualClock::new(START, 1234);
        assert_eq!(
            clock.probe_config(),
            ProbeClockConfig {
                now_ms: START,
                seed: 1234
            }
        );
        assert_eq!(
            clock.start_body("2000-01-01T00:00:00Z"),
            ClockBody::Start {
                mode: ClockMode::Virtual,
                wall: "2000-01-01T00:00:00Z".into(),
                seed: Some(1234),
            }
        );
    }

    #[test]
    fn rfc3339_wall_times_are_read_as_date_now_values() {
        assert_eq!(wall_ms("2000-01-01T00:00:00Z"), Some(START));
        assert_eq!(wall_ms("2026-01-01T09:00:00Z"), Some(1_767_258_000_000.0));
        assert_eq!(wall_ms("2026-01-01T10:00:00+01:00"), Some(1_767_258_000_000.0));
        assert_eq!(wall_ms("2026-01-01t09:00:00.250z"), Some(1_767_258_000_250.0));
        assert_eq!(wall_ms("1969-12-31T23:59:59Z"), Some(-1000.0));
        for bad in ["2026-01-01", "2026-13-01T00:00:00Z", "2026-01-01T09:00:00", "x"] {
            assert_eq!(wall_ms(bad), None, "{bad}");
        }
    }
}
