//! Browserless sessions (spec/services.md, "Browserless sessions and API
//! tests"): what the daemon answers and refuses for one, whatever its
//! engine, and `http.send` in forked sessions and promoted tests.

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use plumb_daemon::{
    engine::{Engine, EngineResult, PromoteTarget, Session, Written},
    Daemon, Dispatch,
};
use plumb_protocol::{
    protocol::{
        Error, ErrorKind, HttpOutcome, HttpSendParams, HttpSendResult, Method, ProbeAccess,
        SessionClient, SessionPromoteParams, SessionSnapshot, TimelineQueryParams,
    },
    timeline::{Event, Stream},
    validate::{errors, Schema},
};
use serde_json::{json, Value};

/// Answers every request, one to `/long` with long headers; one to `/later` is pending, one to `/down`
/// fails, and in a fork one to `/gone` does.
#[derive(Default, Clone)]
struct Slice {
    started: Arc<Mutex<Vec<Session>>>,
    sent: Arc<Mutex<Vec<(String, HttpSendParams)>>>,
}

#[async_trait]
impl Engine for Slice {
    async fn session_started(&self, s: &Session) -> EngineResult<Option<SessionSnapshot>> {
        self.started.lock().unwrap().push(s.clone());
        Ok(None)
    }

    fn probe(&self, s: &Session) -> Option<ProbeAccess> {
        (s.client == SessionClient::None).then(|| ProbeAccess {
            url: "ws://127.0.0.1:1/probe".into(),
            token: format!("token-{}", s.id),
        })
    }

    async fn http_send(&self, s: &Session, p: HttpSendParams) -> EngineResult<HttpSendResult> {
        let mut sent = self.sent.lock().unwrap();
        let outcome = match p.path.as_str() {
            "/later" => HttpOutcome::Pending,
            "/down" => HttpOutcome::Failed,
            "/gone" if s.fork.is_some() => HttpOutcome::Failed,
            _ => HttpOutcome::Answered,
        };
        let headers = p.path == "/long";
        sent.push((s.run.clone(), p));
        Ok(HttpSendResult {
            outcome,
            status: (outcome == HttpOutcome::Answered).then_some(200),
            headers: headers.then(|| [("x-long".to_owned(), "x".repeat(400))].into()),
            body: None,
            text: None,
            failure: (outcome == HttpOutcome::Failed)
                .then_some(plumb_protocol::protocol::HttpFailure::Refused),
            seq: 0,
            bytes: 0,
            handles: vec![],
        })
    }

    async fn events(&self, p: &TimelineQueryParams) -> EngineResult<Vec<Event>> {
        let sent = self.sent.lock().unwrap();
        let from = p.from_seq.unwrap_or(0);
        Ok((0..)
            .zip(sent.iter().filter(|(run, _)| *run == p.run))
            .filter(|(seq, _)| *seq >= from)
            .map(|(seq, _)| Event {
                seq,
                t: seq,
                stream: Stream::Action,
                run: p.run.clone(),
                cause: None,
                origin: None,
                body: json!({}),
            })
            .collect())
    }

    async fn promote_to(
        &self,
        _: &Session,
        params: &SessionPromoteParams,
    ) -> EngineResult<PromoteTarget> {
        Ok(PromoteTarget {
            path: "suite/api.e2e.ts".into(),
            test: format!("@acme/shop::{}", params.name),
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

/// A daemon with one browserless session: the daemon, its engine, the
/// session and its run.
async fn browserless() -> (Daemon, Slice, String, String) {
    let engine = Slice::default();
    let daemon = Daemon::new(engine.clone());
    let reply = call(
        &daemon,
        Method::SessionNew,
        json!({"client": "none", "test": "@acme/shop::prices a cart"}),
    )
    .await
    .unwrap();
    let problems = errors(Schema::Protocol, "SessionNewResult", &reply);
    assert!(problems.is_empty(), "{problems:?}");
    assert_eq!(reply["client"], "none");
    let session = reply["session"].as_str().unwrap().to_owned();
    assert_eq!(
        reply["probe"],
        json!({"url": "ws://127.0.0.1:1/probe", "token": format!("token-{session}")})
    );
    let run = reply["run"].as_str().unwrap().to_owned();
    (daemon, engine, session, run)
}

#[tokio::test]
async fn a_browserless_session_tells_its_engine_and_where_its_probe_connects() {
    let (_, engine, ..) = browserless().await;
    let started = engine.started.lock().unwrap()[0].clone();
    assert_eq!(started.client, SessionClient::None);
    assert_eq!(started.test.as_deref(), Some("@acme/shop::prices a cart"));
}

#[tokio::test]
async fn a_session_with_a_browser_says_nothing_of_a_probe() {
    let engine = Slice::default();
    let daemon = Daemon::new(engine.clone());
    for params in [json!({}), json!({"client": "browser"})] {
        let reply = call(&daemon, Method::SessionNew, params).await.unwrap();
        assert_eq!(reply.get("client"), None, "absent means browser");
        assert_eq!(reply.get("probe"), None);
    }
    assert_eq!(
        engine.started.lock().unwrap()[0].client,
        SessionClient::Browser
    );
}

#[tokio::test]
async fn a_browserless_session_without_a_test_is_invalid_params() {
    let engine = Slice::default();
    let daemon = Daemon::new(engine.clone());
    let error = call(&daemon, Method::SessionNew, json!({"client": "none"}))
        .await
        .unwrap_err();
    assert_eq!(error.data.kind, ErrorKind::InvalidParams);
    assert!(error.message.contains("test"), "{}", error.message);
    assert!(engine.started.lock().unwrap().is_empty());
}

#[tokio::test]
async fn calls_that_need_a_page_are_invalid_params() {
    let (daemon, _, session, _) = browserless().await;
    let button = json!({"role": "button", "name": "Pay"});
    for (method, params) in [
        (Method::AppOpen, json!({"url": "http://shop.test/"})),
        (
            Method::ActPerform,
            json!({"intent": "tap", "locator": button}),
        ),
        (Method::TreeGet, json!({})),
        (
            Method::AssertState,
            json!({"locator": button, "expect": {"visible": true}}),
        ),
        (Method::AppLifecycle, json!({"event": "background"})),
        (Method::ComponentMount, json!({"component": "badge"})),
    ] {
        let mut params = params;
        params["session"] = json!(session);
        let error = call(&daemon, method, params).await.unwrap_err();
        assert_eq!(error.data.kind, ErrorKind::InvalidParams, "{error:?}");
        assert!(error.message.contains(method.as_str()), "{}", error.message);
        assert!(error.message.contains("browserless"), "{}", error.message);
    }
}

async fn send(daemon: &Daemon, session: &str, path: &str) -> Value {
    call(
        daemon,
        Method::HttpSend,
        json!({"session": session, "service": "pricing", "method": "POST", "path": path,
               "body": {"lines": []}, "max_bytes": 4000}),
    )
    .await
    .unwrap()
}

#[tokio::test]
async fn a_fork_of_a_browserless_run_is_browserless_and_sends_its_requests_again() {
    let (daemon, engine, session, run) = browserless().await;
    send(&daemon, &session, "/quote").await;
    send(&daemon, &session, "/later").await;
    send(&daemon, &session, "/orders").await;
    call(&daemon, Method::SessionEnd, json!({"session": session}))
        .await
        .unwrap();
    let fork = call(&daemon, Method::SessionFork, json!({"run": run, "seq": 1}))
        .await
        .unwrap();
    assert_eq!(fork["replayed"], 2);
    let started = engine.started.lock().unwrap()[1].clone();
    assert_eq!(started.client, SessionClient::None);
    // A fork opens in its run's test, whose world it runs in; the engine
    // knows from `fork` that it is not a run of that test.
    assert_eq!(started.test.as_deref(), Some("@acme/shop::prices a cart"));
    assert_eq!(started.fork.unwrap().run, run);
    let sent = engine.sent.lock().unwrap();
    let again: Vec<&str> = sent
        .iter()
        .filter(|(r, _)| fork["run"] == **r)
        .map(|(_, p)| p.path.as_str())
        .collect();
    assert_eq!(again, ["/quote", "/later"]);
}

#[tokio::test]
async fn a_request_that_now_fails_stops_the_fork() {
    let (daemon, _, session, run) = browserless().await;
    send(&daemon, &session, "/gone").await;
    call(&daemon, Method::SessionEnd, json!({"session": session}))
        .await
        .unwrap();
    let error = call(&daemon, Method::SessionFork, json!({"run": run, "seq": 0}))
        .await
        .unwrap_err();
    assert!(error.message.contains("http.send"), "{}", error.message);
    assert_eq!(error.data.next[0].method, Method::TimelineDiverge);
}

#[tokio::test]
async fn a_promoted_test_sends_its_requests_from_a_browserless_session() {
    let (daemon, _, session, _) = browserless().await;
    send(&daemon, &session, "/quote").await;
    // One that failed did not pass, so the test does not repeat it.
    send(&daemon, &session, "/down").await;
    let promoted = call(
        &daemon,
        Method::SessionPromote,
        json!({"session": session, "name": "prices a cart", "language": "typescript"}),
    )
    .await
    .unwrap();
    let code = promoted["code"].as_str().unwrap();
    assert!(
        code.contains(
            r#"await session.send("pricing", { body: { lines: [] }, method: "POST", path: "/quote" });"#
        ),
        "{code}"
    );
    assert!(!code.contains("/down"), "{code}");
    assert!(
        code.contains(r#"{ test: "@acme/shop::prices a cart", client: "none" }"#),
        "{code}"
    );
}

#[tokio::test]
async fn a_request_whose_reply_did_not_fit_was_still_sent_and_is_sent_again() {
    let (daemon, engine, session, run) = browserless().await;
    let params = json!({
        "session": session, "service": "shop", "method": "GET", "path": "/long", "max_bytes": 100
    });
    let error = call(&daemon, Method::HttpSend, params).await.unwrap_err();
    assert_eq!(error.data.kind, ErrorKind::ToolError);
    call(&daemon, Method::SessionEnd, json!({"session": session}))
        .await
        .unwrap();
    // How little of the reply the first session read is no reason to fail.
    let fork = json!({"run": run, "seq": 0});
    let fork = call(&daemon, Method::SessionFork, fork).await.unwrap();
    assert_eq!(fork["replayed"], 1);
    let sent = engine.sent.lock().unwrap();
    assert_eq!(sent.len(), 2);
    assert_eq!(sent[1].1.path, "/long");
}
