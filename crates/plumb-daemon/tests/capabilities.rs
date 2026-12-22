//! Capabilities: what `session.new` grants, the ceiling `plumb up` sets, and
//! the calls the daemon refuses for a capability the session lacks
//! (spec/agents.md, "Capabilities").

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use plumb_daemon::{
    engine::{Engine, EngineResult, PromoteTarget, Session, Written},
    Daemon, Dispatch,
};
use plumb_protocol::{
    protocol::{
        Capability, Error, ErrorKind, GapFinding, GraphGapsParams, GraphGapsResult, Method,
        NextCall, SessionPromoteParams,
    },
    validate::{errors, Schema},
};
use serde_json::{json, Value};

/// Remembers what it was asked, and answers fork and promote.
#[derive(Default, Clone)]
struct Recorder {
    started: Arc<Mutex<Vec<Session>>>,
    promoted: Arc<Mutex<usize>>,
}

#[async_trait]
impl Engine for Recorder {
    async fn session_started(
        &self,
        session: &Session,
    ) -> EngineResult<Option<plumb_protocol::protocol::SessionSnapshot>> {
        self.started.lock().unwrap().push(session.clone());
        Ok(None)
    }

    async fn promote_to(
        &self,
        _: &Session,
        params: &SessionPromoteParams,
    ) -> EngineResult<PromoteTarget> {
        *self.promoted.lock().unwrap() += 1;
        Ok(PromoteTarget {
            path: "e2e/suite/promoted.e2e.ts".into(),
            test: params.name.clone(),
            client: "@plumb/client".into(),
        })
    }

    async fn write_test(&self, _: &Session, _: &PromoteTarget, _: &str) -> EngineResult<Written> {
        Ok(Written::default())
    }
}

async fn call(daemon: &Daemon, method: Method, params: Value) -> Result<Value, Error> {
    daemon.call(method, params).await
}

fn granted(reply: &Value) -> Vec<String> {
    reply["capabilities"]
        .as_array()
        .expect("the reply lists the capabilities granted")
        .iter()
        .map(|c| c.as_str().unwrap().to_string())
        .collect()
}

fn names(caps: &[Capability]) -> Vec<String> {
    caps.iter()
        .map(|c| {
            serde_json::to_value(c)
                .unwrap()
                .as_str()
                .unwrap()
                .to_string()
        })
        .collect()
}

fn assert_schema_valid(def: &str, value: &Value) {
    let problems = errors(Schema::Protocol, def, value);
    assert!(problems.is_empty(), "{def}: {problems:?}\n{value:#}");
}

fn assert_denied(e: &Error, needed: &[&str]) {
    assert_eq!(e.data.kind, ErrorKind::CapabilityDenied, "{e:?}");
    let choices: Vec<&str> = e
        .data
        .choices
        .as_ref()
        .expect("capability_denied lists what was needed as choices")
        .iter()
        .map(|c| c.value.as_str())
        .collect();
    assert_eq!(choices, needed);
    for want in needed {
        assert!(
            e.message.contains(want),
            "the message names {want}: {}",
            e.message
        );
    }
    assert_schema_valid("Error", &serde_json::to_value(e).unwrap());
}

#[tokio::test]
async fn a_session_with_no_capabilities_asked_for_is_granted_all_of_them() {
    let daemon = Daemon::new(Recorder::default());
    let reply = call(&daemon, Method::SessionNew, json!({})).await.unwrap();
    assert_eq!(granted(&reply), names(&Capability::ALL));
    assert_schema_valid("SessionNewResult", &reply);
}

#[tokio::test]
async fn a_session_is_granted_only_what_it_asked_for() {
    let daemon = Daemon::new(Recorder::default());
    let reply = call(
        &daemon,
        Method::SessionNew,
        json!({"capabilities": ["promote", "record"]}),
    )
    .await
    .unwrap();
    // Listed in the order the schema lists them, whatever order was asked.
    assert_eq!(granted(&reply), ["record", "promote"]);

    let none = call(&daemon, Method::SessionNew, json!({"capabilities": []}))
        .await
        .unwrap();
    assert_eq!(granted(&none), Vec::<String>::new());
}

#[tokio::test]
async fn the_engine_sees_the_capabilities_a_session_was_granted() {
    let engine = Recorder::default();
    let daemon = Daemon::new(engine.clone());
    call(
        &daemon,
        Method::SessionNew,
        json!({"capabilities": ["real_clock"]}),
    )
    .await
    .unwrap();
    let started = engine.started.lock().unwrap();
    assert_eq!(started[0].capabilities, vec![Capability::RealClock]);
}

#[tokio::test]
async fn the_daemon_s_ceiling_caps_what_any_session_is_granted() {
    let daemon = Daemon::new(Recorder::default())
        .with_ceiling(vec![Capability::Record, Capability::Promote]);
    let all = call(&daemon, Method::SessionNew, json!({})).await.unwrap();
    assert_eq!(granted(&all), ["record", "promote"]);
    let some = call(
        &daemon,
        Method::SessionNew,
        json!({"capabilities": ["pass_through", "promote"]}),
    )
    .await
    .unwrap();
    assert_eq!(granted(&some), ["promote"]);
}

#[tokio::test]
async fn promoting_a_session_without_promote_is_denied_before_the_engine_runs() {
    let engine = Recorder::default();
    let daemon = Daemon::new(engine.clone());
    let reply = call(
        &daemon,
        Method::SessionNew,
        json!({"capabilities": ["record"]}),
    )
    .await
    .unwrap();
    let session = reply["session"].as_str().unwrap();
    let e = call(
        &daemon,
        Method::SessionPromote,
        json!({"session": session, "name": "pays", "language": "typescript"}),
    )
    .await
    .unwrap_err();
    assert_denied(&e, &["promote"]);
    assert_eq!(*engine.promoted.lock().unwrap(), 0);
    // The next call starts a session that may promote, keeping what this
    // one had.
    let next = &e.data.next[0];
    assert_eq!(next.method, Method::SessionNew);
    assert_eq!(
        next.params.as_ref().unwrap()["capabilities"],
        json!(["record", "promote"])
    );
}

#[tokio::test]
async fn a_session_granted_promote_promotes() {
    let engine = Recorder::default();
    let daemon = Daemon::new(engine.clone());
    let reply = call(&daemon, Method::SessionNew, json!({})).await.unwrap();
    let session = reply["session"].as_str().unwrap();
    call(
        &daemon,
        Method::SessionPromote,
        json!({"session": session, "name": "pays", "language": "typescript"}),
    )
    .await
    .unwrap();
    assert_eq!(*engine.promoted.lock().unwrap(), 1);
}

#[tokio::test]
async fn forking_a_run_whose_session_lacked_fork_is_denied() {
    let engine = Recorder::default();
    let daemon = Daemon::new(engine.clone());
    let reply = call(
        &daemon,
        Method::SessionNew,
        json!({"capabilities": ["promote"]}),
    )
    .await
    .unwrap();
    let run = reply["run"].as_str().unwrap();
    let e = call(&daemon, Method::SessionFork, json!({"run": run, "seq": 3}))
        .await
        .unwrap_err();
    assert_denied(&e, &["fork"]);
    assert_eq!(engine.started.lock().unwrap().len(), 1, "no fork started");
}

#[tokio::test]
async fn a_fork_is_never_granted_more_than_the_session_that_made_the_run() {
    let engine = Recorder::default();
    let daemon = Daemon::new(engine.clone());
    let reply = call(
        &daemon,
        Method::SessionNew,
        json!({"capabilities": ["fork", "promote"]}),
    )
    .await
    .unwrap();
    let run = reply["run"].as_str().unwrap().to_string();
    call(
        &daemon,
        Method::SessionEnd,
        json!({"session": reply["session"]}),
    )
    .await
    .unwrap();
    let e = call(
        &daemon,
        Method::SessionFork,
        json!({"run": run, "seq": 3, "capabilities": ["promote", "pass_through", "record"]}),
    )
    .await
    .unwrap_err();
    assert_denied(&e, &["pass_through", "record"]);

    // Without capabilities, the fork gets what the run's session had.
    let forked = call(&daemon, Method::SessionFork, json!({"run": run, "seq": 3}))
        .await
        .unwrap();
    assert_eq!(granted(&forked), ["promote", "fork"]);
    let started = engine.started.lock().unwrap();
    assert_eq!(
        started.last().unwrap().capabilities,
        vec![Capability::Promote, Capability::Fork]
    );
}

#[tokio::test]
async fn a_run_keeps_its_capabilities_after_its_session_ends() {
    let daemon = Daemon::new(Recorder::default());
    let reply = call(
        &daemon,
        Method::SessionNew,
        json!({"capabilities": ["promote"]}),
    )
    .await
    .unwrap();
    let (session, run) = (
        reply["session"].as_str().unwrap(),
        reply["run"].as_str().unwrap(),
    );
    call(&daemon, Method::SessionEnd, json!({"session": session}))
        .await
        .unwrap();
    let e = call(&daemon, Method::SessionFork, json!({"run": run, "seq": 0}))
        .await
        .unwrap_err();
    assert_denied(&e, &["fork"]);
}

#[test]
fn engines_build_the_same_denial_for_what_a_world_needs() {
    // An engine refuses a world that needs a capability the session lacks
    // (a pass-through host, a real clock, recording) with this error.
    let e = plumb_daemon::capability_denied(
        &[Capability::PassThrough],
        &[Capability::Promote],
        "the world declares pass-through host api.example.com",
    );
    assert_denied(&e, &["pass_through"]);
    assert!(e.message.contains("api.example.com"), "{}", e.message);
    assert_eq!(e.data.next[0].method, Method::SessionNew);
    assert_eq!(
        e.data.next[0].params.as_ref().unwrap()["capabilities"],
        json!(["pass_through", "promote"])
    );
}

#[tokio::test]
async fn a_denial_never_suggests_a_session_the_ceiling_would_not_grant() {
    let daemon = Daemon::new(Recorder::default())
        .with_ceiling(vec![Capability::Record, Capability::Promote]);
    let reply = call(
        &daemon,
        Method::SessionNew,
        json!({"capabilities": ["record"]}),
    )
    .await
    .unwrap();
    let session = reply["session"].as_str().unwrap();
    let run = reply["run"].as_str().unwrap();

    // promote is under the ceiling: a new session would get it.
    let e = call(
        &daemon,
        Method::SessionPromote,
        json!({"session": session, "name": "pays", "language": "typescript"}),
    )
    .await
    .unwrap_err();
    assert_eq!(e.data.next[0].method, Method::SessionNew);

    // fork is not: no session this daemon starts could fork, so the error
    // says why and suggests nothing.
    let e = call(&daemon, Method::SessionFork, json!({"run": run, "seq": 0}))
        .await
        .unwrap_err();
    assert_denied(&e, &["fork"]);
    assert!(e.data.next.is_empty(), "{:?}", e.data.next);
    assert!(
        e.message.contains("plumb up --capabilities"),
        "{}",
        e.message
    );
}

/// Grants anything, then refuses the world for lacking pass_through, as
/// an engine does when a world declares a pass-through host.
struct NeedsPassThrough;

#[async_trait]
impl Engine for NeedsPassThrough {
    async fn session_started(
        &self,
        session: &Session,
    ) -> EngineResult<Option<plumb_protocol::protocol::SessionSnapshot>> {
        Err(plumb_daemon::capability_denied(
            &[Capability::PassThrough],
            &session.capabilities,
            "the world declares pass-through host api.example.com",
        ))
    }
}

#[tokio::test]
async fn an_engine_s_denial_is_held_to_the_ceiling_too() {
    let daemon = Daemon::new(NeedsPassThrough).with_ceiling(vec![Capability::Promote]);
    let e = call(&daemon, Method::SessionNew, json!({}))
        .await
        .unwrap_err();
    assert_denied(&e, &["pass_through"]);
    assert!(e.data.next.is_empty(), "{:?}", e.data.next);
}

/// Its one gap is closed from a fork, or else from a new session.
struct Gaps;

#[async_trait]
impl Engine for Gaps {
    async fn graph_gaps(
        &self,
        _: GraphGapsParams,
        _: &[Capability],
    ) -> EngineResult<GraphGapsResult> {
        let call = |method, params| NextCall {
            method,
            params: Some(params),
            why: None,
        };
        Ok(GraphGapsResult {
            base: "a".repeat(40),
            run: None,
            unexercised: Some(vec![GapFinding {
                id: "g:1".into(),
                target: "button \"Pay\"".into(),
                line: "no test presses it".into(),
                tests: None,
                next: vec![
                    call(Method::SessionFork, json!({"run": "r-1", "seq": 0})),
                    call(Method::SessionNew, json!({})),
                ],
            }]),
            unverified: None,
            blocked: None,
            bytes: 0,
            handles: vec![],
        })
    }
}

#[tokio::test]
async fn a_gap_never_suggests_a_fork_the_ceiling_would_not_grant() {
    for (ceiling, first) in [
        (vec![Capability::Fork, Capability::Promote], "session.fork"),
        (vec![Capability::Promote], "session.new"),
    ] {
        let daemon = Daemon::new(Gaps).with_ceiling(ceiling);
        let reply = call(&daemon, Method::GraphGaps, json!({})).await.unwrap();
        assert_eq!(reply["unexercised"][0]["next"][0]["method"], first);
    }
}

#[tokio::test]
async fn a_fork_of_a_fork_is_held_to_the_fork_s_grant() {
    let daemon = Daemon::new(Recorder::default());
    let reply = call(&daemon, Method::SessionNew, json!({})).await.unwrap();
    let run = reply["run"].as_str().unwrap();
    call(
        &daemon,
        Method::SessionEnd,
        json!({"session": reply["session"]}),
    )
    .await
    .unwrap();
    let forked = call(
        &daemon,
        Method::SessionFork,
        json!({"run": run, "seq": 1, "capabilities": ["promote"]}),
    )
    .await
    .unwrap();
    assert_schema_valid("SessionForkResult", &forked);
    assert_eq!(granted(&forked), ["promote"]);
    let e = call(
        &daemon,
        Method::SessionFork,
        json!({"run": forked["run"], "seq": 0}),
    )
    .await
    .unwrap_err();
    assert_denied(&e, &["fork"]);
}

/// Fails to start every session.
struct Refuses;

#[async_trait]
impl Engine for Refuses {
    async fn session_started(
        &self,
        _: &Session,
    ) -> EngineResult<Option<plumb_protocol::protocol::SessionSnapshot>> {
        Err(plumb_protocol::tool::ToolError::Internal("no browser".into()).into())
    }
}

#[tokio::test]
async fn a_session_that_never_started_leaves_no_run_to_fork() {
    let daemon = Daemon::new(Refuses).with_ceiling(vec![Capability::Promote]);
    call(
        &daemon,
        Method::SessionNew,
        json!({"capabilities": ["promote"]}),
    )
    .await
    .unwrap_err();
    assert_eq!(daemon.known_runs(), 0);
}

#[tokio::test]
async fn a_session_records_the_dep_hash_it_was_given() {
    let engine = Recorder::default();
    let daemon = Daemon::new(engine.clone());
    let hash = format!("sha256:{}", "a".repeat(64));
    call(&daemon, Method::SessionNew, json!({"dep_hash": hash}))
        .await
        .unwrap();
    call(&daemon, Method::SessionNew, json!({})).await.unwrap();
    let started = engine.started.lock().unwrap();
    assert_eq!(started[0].dep_hash.as_deref(), Some(hash.as_str()));
    assert_eq!(started[1].dep_hash, None);
}
