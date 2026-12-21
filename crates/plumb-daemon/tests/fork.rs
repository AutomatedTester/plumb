//! `session.fork` (spec/agents.md, "Forking and promoting"): a new session
//! branched from a point in a finished run, by replaying the run's actions
//! up to that point, ready to be driven on and promoted.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

use async_trait::async_trait;
use plumb_daemon::{
    engine::{Engine, EngineResult, ForkPoint, PromoteTarget, Session, Written},
    Daemon, Dispatch,
};
use plumb_protocol::{
    protocol::{
        ActPerformParams, ActPerformResult, AppOpenParams, AppOpenResult, AssertResult,
        AssertStateParams, Error, ErrorKind, Method, Outcome, SessionPromoteParams,
        SessionSnapshot, SnapshotInfo, SnapshotRestoreParams, TimelineQueryParams, TreeDiff,
    },
    timeline::{Event, Stream},
    validate::{errors, Schema},
};
use serde_json::{json, Value};

/// Each call that acts appends one event to its run, so the seq of a
/// step's last event is known. In a forked session, an element named
/// "Gone" is no longer there, as after a code change.
#[derive(Default, Clone)]
struct App {
    events: Arc<Mutex<HashMap<String, Vec<String>>>>,
    started: Arc<Mutex<Vec<Session>>>,
    ended: Arc<Mutex<Vec<String>>>,
}

impl App {
    fn log(&self, session: &Session, what: String) {
        self.events
            .lock()
            .unwrap()
            .entry(session.run.clone())
            .or_default()
            .push(what);
    }
}

#[async_trait]
impl Engine for App {
    async fn session_started(&self, s: &Session) -> EngineResult<Option<SessionSnapshot>> {
        self.started.lock().unwrap().push(s.clone());
        Ok(None)
    }

    async fn session_ended(&self, s: &Session) -> EngineResult<()> {
        self.ended.lock().unwrap().push(s.id.clone());
        Ok(())
    }

    async fn app_open(&self, s: &Session, p: AppOpenParams) -> EngineResult<AppOpenResult> {
        self.log(s, format!("open {}", p.url));
        Ok(AppOpenResult { version: 1 })
    }

    async fn act(&self, s: &Session, p: ActPerformParams) -> EngineResult<ActPerformResult> {
        let name = p.locator.name.clone().unwrap_or_default();
        if s.fork.is_some() && name == "Gone" {
            return Err(Error::new(ErrorKind::NotFound, "no button \"Gone\""));
        }
        self.log(s, format!("tap {name}"));
        Ok(ActPerformResult {
            outcome: Outcome::Pass,
            received_by: "n1".into(),
            diff: TreeDiff {
                from_version: 1,
                to_version: 2,
                ops: vec![],
            },
            bytes: None,
            handles: None,
        })
    }

    async fn assert_state(&self, s: &Session, _: AssertStateParams) -> EngineResult<AssertResult> {
        self.log(s, "assert".into());
        Ok(AssertResult {
            outcome: Outcome::Pass,
            detail: "ok".into(),
            events: None,
        })
    }

    async fn snapshot_restore(
        &self,
        s: &Session,
        p: SnapshotRestoreParams,
    ) -> EngineResult<SnapshotInfo> {
        self.log(s, format!("restore {}", p.id));
        Ok(SnapshotInfo {
            id: p.id,
            name: "cart".into(),
            blob: format!("sha256:{}", "b".repeat(64)),
            bytes: 1,
            databases: None,
        })
    }

    async fn events(&self, q: &TimelineQueryParams) -> EngineResult<Vec<Event>> {
        let all = self.events.lock().unwrap();
        let Some(run) = all.get(&q.run) else {
            return Err(Error::new(ErrorKind::NotFound, "no run"));
        };
        Ok(run
            .iter()
            .enumerate()
            .skip(q.from_seq.unwrap_or(0) as usize)
            .map(|(seq, what)| Event {
                seq: seq as u64,
                t: seq as u64,
                stream: Stream::Action,
                run: q.run.clone(),
                cause: None,
                origin: None,
                body: json!({ "what": what }),
            })
            .collect())
    }

    async fn promote_to(
        &self,
        _: &Session,
        p: &SessionPromoteParams,
    ) -> EngineResult<PromoteTarget> {
        Ok(PromoteTarget {
            path: format!("suite/{}.test.ts", p.name),
            test: p.name.clone(),
            client: "@plumb/client".into(),
        })
    }

    async fn write_test(&self, _: &PromoteTarget, _: &str) -> EngineResult<Written> {
        Ok(Written::default())
    }
}

async fn call(daemon: &Daemon, method: Method, params: Value) -> Result<Value, Error> {
    daemon.call(method, params).await
}

fn snapshot_id() -> String {
    format!("sha256:{}", "a".repeat(64))
}

/// A finished run: restore (seq 0), open (1), tap Cart (2), assert (3),
/// tap Gone (4), tap Pay (5).
async fn finished_run(daemon: &Daemon) -> String {
    let r = call(daemon, Method::SessionNew, json!({})).await.unwrap();
    let s = r["session"].as_str().unwrap().to_string();
    let tap = |name: &str| json!({"session": s, "intent": "tap", "locator": {"role": "button", "name": name}});
    let steps = [
        (
            Method::SnapshotRestore,
            json!({"session": s, "id": snapshot_id()}),
        ),
        (
            Method::AppOpen,
            json!({"session": s, "url": "http://shop.test/"}),
        ),
        (Method::ActPerform, tap("Cart")),
        (
            Method::AssertState,
            json!({"session": s, "locator": {"role": "button", "name": "Cart"}, "expect": {"visible": true}}),
        ),
        (Method::ActPerform, tap("Gone")),
        (Method::ActPerform, tap("Pay")),
    ];
    for (method, params) in steps {
        call(daemon, method, params).await.unwrap();
    }
    call(daemon, Method::SessionEnd, json!({"session": s}))
        .await
        .unwrap();
    r["run"].as_str().unwrap().to_string()
}

#[tokio::test]
async fn a_fork_replays_the_run_s_actions_up_to_its_point() {
    let engine = App::default();
    let daemon = Daemon::new(engine.clone());
    let run = finished_run(&daemon).await;
    let r = call(&daemon, Method::SessionFork, json!({"run": run, "seq": 3}))
        .await
        .unwrap();
    let problems = errors(Schema::Protocol, "SessionForkResult", &r);
    assert!(problems.is_empty(), "{problems:?}\n{r}");
    assert_eq!(r["from"], json!({"run": run, "seq": 3}));
    assert_eq!(
        r["replayed"], 3,
        "restore, open and tap Cart; assertions are not replayed"
    );
    assert_eq!(r["snapshot"], snapshot_id());
    let forked_run = r["run"].as_str().unwrap();
    assert_ne!(forked_run, run);
    let log = engine.events.lock().unwrap()[forked_run].clone();
    assert_eq!(
        log,
        [
            format!("restore {}", snapshot_id()),
            "open http://shop.test/".into(),
            "tap Cart".into()
        ]
    );
    // The engine knew the session was a fork, and of what.
    let started = engine.started.lock().unwrap();
    assert_eq!(
        started.last().unwrap().fork,
        Some(ForkPoint {
            run: run.clone(),
            seq: 3
        })
    );
}

#[tokio::test]
async fn the_forked_session_can_be_driven_on_and_promoted() {
    let daemon = Daemon::new(App::default());
    let run = finished_run(&daemon).await;
    let r = call(&daemon, Method::SessionFork, json!({"run": run, "seq": 2}))
        .await
        .unwrap();
    let s = r["session"].as_str().unwrap();
    call(
        &daemon,
        Method::ActPerform,
        json!({"session": s, "intent": "tap", "locator": {"role": "button", "name": "Checkout"}}),
    )
    .await
    .unwrap();
    let promoted = call(
        &daemon,
        Method::SessionPromote,
        json!({"session": s, "name": "checks out", "language": "typescript"}),
    )
    .await
    .unwrap();
    let code = promoted["code"].as_str().unwrap();
    let cart = code.find(r#"role("button", "Cart").tap()"#).expect(code);
    let checkout = code
        .find(r#"role("button", "Checkout").tap()"#)
        .expect(code);
    assert!(cart < checkout, "{code}");
    assert!(code.contains("snapshot.restore"), "{code}");
}

#[tokio::test]
async fn a_fork_whose_replay_cannot_find_an_element_is_not_found_and_points_to_divergence() {
    let engine = App::default();
    let daemon = Daemon::new(engine.clone());
    let run = finished_run(&daemon).await;
    let e = call(&daemon, Method::SessionFork, json!({"run": run, "seq": 5}))
        .await
        .unwrap_err();
    assert_eq!(e.data.kind, ErrorKind::NotFound);
    let next = &e.data.next[0];
    assert_eq!(next.method, Method::TimelineDiverge);
    let forked_run = next.params.as_ref().unwrap()["run"]
        .as_str()
        .unwrap()
        .to_string();
    assert_ne!(forked_run, run);
    // The half-replayed session was ended, not left open.
    let started = engine.started.lock().unwrap().last().unwrap().clone();
    assert_eq!(started.run, forked_run);
    assert!(engine.ended.lock().unwrap().contains(&started.id));
}

#[tokio::test]
async fn a_live_run_cannot_be_forked() {
    let daemon = Daemon::new(App::default());
    let r = call(&daemon, Method::SessionNew, json!({})).await.unwrap();
    let e = call(
        &daemon,
        Method::SessionFork,
        json!({"run": r["run"], "seq": 0}),
    )
    .await
    .unwrap_err();
    assert_eq!(e.data.kind, ErrorKind::InvalidParams);
    assert_eq!(e.data.next[0].method, Method::SessionEnd);
}

#[tokio::test]
async fn a_run_this_daemon_does_not_know_is_not_found() {
    let daemon = Daemon::new(App::default());
    let e = call(
        &daemon,
        Method::SessionFork,
        json!({"run": "r-elsewhere", "seq": 0}),
    )
    .await
    .unwrap_err();
    assert_eq!(e.data.kind, ErrorKind::NotFound);
    assert!(e.message.contains("r-elsewhere"), "{}", e.message);
}

#[tokio::test]
async fn a_fork_of_a_fork_replays_the_whole_chain() {
    let engine = App::default();
    let daemon = Daemon::new(engine.clone());
    let run = finished_run(&daemon).await;
    let first = call(&daemon, Method::SessionFork, json!({"run": run, "seq": 2}))
        .await
        .unwrap();
    let s = first["session"].as_str().unwrap();
    call(
        &daemon,
        Method::ActPerform,
        json!({"session": s, "intent": "tap", "locator": {"role": "button", "name": "More"}}),
    )
    .await
    .unwrap();
    call(&daemon, Method::SessionEnd, json!({"session": s}))
        .await
        .unwrap();
    let second = call(
        &daemon,
        Method::SessionFork,
        json!({"run": first["run"], "seq": 3}),
    )
    .await
    .unwrap();
    assert_eq!(second["replayed"], 4);
    let log = engine.events.lock().unwrap()[second["run"].as_str().unwrap()].clone();
    assert_eq!(log.last().unwrap(), "tap More");
}
