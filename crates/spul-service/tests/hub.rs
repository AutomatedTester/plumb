//! The hub service probes connect to, driven by a stand-in probe speaking
//! the contract's messages over a real WebSocket.

use std::collections::BTreeMap;

use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use spul_protocol::services::PeriodicWork;
use spul_protocol::timeline::ClockMode;
use spul_service::{Admits, Hub, HubEvent, Member, SessionClock, TokenKey};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

type Probe = WebSocketStream<MaybeTlsStream<TcpStream>>;

const START: f64 = 946684800000.0;

async fn hub() -> (Hub, tokio::sync::mpsc::UnboundedReceiver<HubEvent>, String) {
    let (hub, events) = Hub::new(TokenKey::from_bytes([9; 32]));
    let (url, listener) = hub.listen("127.0.0.1:0".parse().unwrap()).await.unwrap();
    // The listener stops when its handle is dropped: keep it for the test.
    std::mem::forget(listener);
    let sweep = PeriodicWork {
        name: "sweep".into(),
        every_ms: 60000,
    };
    let cart = Admits {
        periodic: vec![sweep],
        workers: 2,
    };
    let services: BTreeMap<String, Admits> = [
        ("cart".to_string(), cart),
        ("pricing".to_string(), Admits::default()),
    ]
    .into();
    hub.open(
        "s1",
        SessionClock {
            clock: ClockMode::Virtual,
            now_ms: START,
            seed: 7,
        },
        services,
    );
    (hub, events, url)
}

async fn send(probe: &mut Probe, message: Value) {
    probe
        .send(Message::Text(message.to_string().into()))
        .await
        .unwrap();
}

/// The next text message, or `None` once the hub closes the connection;
/// with the close reason, if any.
async fn next(probe: &mut Probe) -> Result<Value, String> {
    loop {
        match probe.next().await {
            Some(Ok(Message::Text(t))) => return Ok(serde_json::from_str(&t).unwrap()),
            Some(Ok(Message::Close(frame))) => {
                return Err(frame.map(|f| f.reason.to_string()).unwrap_or_default())
            }
            Some(Ok(_)) => continue,
            Some(Err(e)) => return Err(e.to_string()),
            None => return Err("closed".into()),
        }
    }
}

fn hello(service: &str, pid: u64, token: &str) -> Value {
    json!({ "type": "hello", "protocol": 1, "service": service, "runtime_version": "node 22.0.0",
            "pid": pid, "token": token, "probe": "test 1" })
}

async fn connect(url: &str, hub: &Hub, service: &str, pid: u64) -> (Probe, Value) {
    connect_as(url, hub, Member::start(service), pid).await
}

async fn connect_as(url: &str, hub: &Hub, member: Member, pid: u64) -> (Probe, Value) {
    let (mut probe, _) = tokio_tungstenite::connect_async(url).await.unwrap();
    let token = hub.key().sign("s1", &member);
    send(&mut probe, hello(&member.service, pid, &token)).await;
    let welcome = next(&mut probe).await.expect("welcome");
    (probe, welcome)
}

/// Waits until `check` holds, woken by the hub's changes.
async fn until(hub: &Hub, check: impl Fn() -> bool) {
    let mut changes = hub.changes();
    while !check() {
        changes.changed().await.unwrap();
    }
}

#[tokio::test]
async fn a_probe_with_its_token_is_welcomed_with_the_session_s_clock_and_its_periodic_work() {
    let (hub, mut events, url) = hub().await;
    let (_probe, welcome) = connect(&url, &hub, "cart", 41).await;
    assert_eq!(
        welcome,
        json!({ "type": "welcome", "session": "s1", "clock": "virtual", "now_ms": START, "seed": 7,
                "periodic": [{ "name": "sweep", "every_ms": 60000 }] })
    );
    assert_eq!(
        events.recv().await.unwrap(),
        HubEvent::Connected {
            session: "s1".into(),
            service: "cart".into(),
            pid: 41
        }
    );
    assert_eq!(
        hub.connected("s1").into_iter().collect::<Vec<_>>(),
        [Member::start("cart")]
    );
}

#[tokio::test]
async fn a_wrong_token_or_another_service_s_token_is_refused() {
    let (hub, _events, url) = hub().await;
    for (service, token) in [
        ("cart", "nope".to_string()),
        ("cart", hub.key().sign("s1", &Member::start("pricing"))),
        ("cart", hub.key().sign("s2", &Member::start("cart"))),
        ("billing", hub.key().sign("s1", &Member::start("billing"))),
    ] {
        let (mut probe, _) = tokio_tungstenite::connect_async(&url).await.unwrap();
        send(&mut probe, hello(service, 1, &token)).await;
        let refused = next(&mut probe).await.unwrap_err();
        assert!(refused.contains("token"), "{service}/{token}: {refused}");
    }
    let (_first, _) = connect(&url, &hub, "cart", 7).await;
    let (_worker, welcome) = connect(&url, &hub, "cart", 8).await;
    assert_eq!(
        welcome["type"], "welcome",
        "another process of the same service is admitted"
    );
}

#[tokio::test]
async fn a_workers_probe_is_told_apart_by_its_token() {
    let (hub, _events, url) = hub().await;
    let (start, second) = (Member::start("cart"), Member::worker("cart", 1));
    let (mut worker, welcome) = connect_as(&url, &hub, second.clone(), 8).await;
    assert_eq!(welcome["periodic"][0]["name"], "sweep");
    assert_eq!(hub.connected("s1"), [second.clone()].into());
    let (_web, _) = connect(&url, &hub, "cart", 7).await;
    assert_eq!(hub.connected("s1"), [start, second].into());

    // Its work is its service's.
    let work = json!({ "type": "work", "items": [{ "kind": "job", "id": "mail 1" }], "next_due_ms": null });
    send(&mut worker, work).await;
    until(&hub, || {
        hub.busy("s1")
            .iter()
            .any(|(s, w)| s == "cart" && w.id == "mail 1")
    })
    .await;

    // A worker the service does not have, or that another service has.
    for (service, member) in [
        ("cart", Member::worker("cart", 2)),
        ("pricing", Member::worker("pricing", 0)),
        ("pricing", Member::worker("cart", 0)),
    ] {
        let (mut probe, _) = tokio_tungstenite::connect_async(&url).await.unwrap();
        let token = hub.key().sign("s1", &member);
        send(&mut probe, hello(service, 9, &token)).await;
        let refused = next(&mut probe).await.unwrap_err();
        assert!(refused.contains("token"), "{member}: {refused}");
    }
}

#[tokio::test]
async fn a_protocol_the_hub_does_not_speak_is_refused() {
    let (hub, _events, url) = hub().await;
    let (mut probe, _) = tokio_tungstenite::connect_async(&url).await.unwrap();
    let mut h = hello("cart", 1, &hub.key().sign("s1", &Member::start("cart")));
    h["protocol"] = json!(2);
    send(&mut probe, h).await;
    assert!(next(&mut probe).await.unwrap_err().contains("protocol 2"));
}

#[tokio::test]
async fn a_second_hello_is_refused_with_a_reason() {
    let (hub, _events, url) = hub().await;
    let (mut probe, _) = connect(&url, &hub, "cart", 1).await;
    send(
        &mut probe,
        hello("cart", 1, &hub.key().sign("s1", &Member::start("cart"))),
    )
    .await;
    assert!(next(&mut probe).await.unwrap_err().contains("hello"));
}

#[tokio::test]
async fn a_process_is_busy_until_it_first_reports_its_work() {
    let (hub, _events, url) = hub().await;
    let (mut probe, _) = connect(&url, &hub, "cart", 1).await;
    assert!(!hub.idle("s1"));
    assert_eq!(hub.busy("s1").len(), 1);
    send(
        &mut probe,
        json!({ "type": "work", "items": [], "next_due_ms": null }),
    )
    .await;
    until(&hub, || hub.idle("s1")).await;
    assert!(hub.busy("s1").is_empty());
}

#[tokio::test]
async fn a_refused_advance_leaves_the_clock_where_it_was() {
    let (hub, _events, url) = hub().await;
    let (probe, _) = connect(&url, &hub, "cart", 1).await;
    answer_advances(
        probe,
        |c| json!({ "type": "reply", "id": c["id"], "error": "no" }),
    );
    assert!(hub.advance("s1", START + 5.0).await.is_err());
    let (_late, welcome) = connect(&url, &hub, "pricing", 2).await;
    assert_eq!(welcome["now_ms"], json!(START));
}

#[tokio::test]
async fn probes_that_do_not_answer_share_one_deadline() {
    let (hub, _events, url) = hub().await;
    hub.set_reply_timeout(std::time::Duration::from_millis(300));
    let mut silent = Vec::new();
    for pid in 1..=3 {
        silent.push(connect(&url, &hub, "cart", pid).await.0);
    }
    let started = std::time::Instant::now();
    let e = hub.advance("s1", START + 1.0).await.unwrap_err();
    assert!(format!("{e:?}").contains("did not move its clock"), "{e:?}");
    assert!(
        started.elapsed() < std::time::Duration::from_millis(800),
        "{:?}",
        started.elapsed()
    );
}

#[tokio::test]
async fn the_listener_stops_when_its_handle_is_dropped() {
    let (hub, _events) = Hub::new(TokenKey::from_bytes([1; 32]));
    let (url, listener) = hub.listen("127.0.0.1:0".parse().unwrap()).await.unwrap();
    drop(listener);
    tokio::task::yield_now().await;
    assert!(tokio_tungstenite::connect_async(&url).await.is_err());
}

#[tokio::test]
async fn a_service_is_busy_while_any_process_has_work_that_is_not_periodic() {
    let (hub, _events, url) = hub().await;
    let (mut a, _) = connect(&url, &hub, "cart", 1).await;
    let (mut b, _) = connect(&url, &hub, "cart", 2).await;
    send(&mut a, json!({ "type": "work", "items": [{ "kind": "other", "id": "sweep", "periodic": true }], "next_due_ms": null })).await;
    send(&mut b, json!({ "type": "work", "items": [{ "kind": "request", "id": "GET /cart" }], "next_due_ms": START + 500.0 })).await;
    until(&hub, || hub.next_due("s1") == Some(START + 500.0)).await;
    let busy = hub.busy("s1");
    assert_eq!(busy.len(), 1);
    assert_eq!(busy[0].0, "cart");
    assert_eq!(busy[0].1.id, "GET /cart");
    send(
        &mut b,
        json!({ "type": "work", "items": [], "next_due_ms": null }),
    )
    .await;
    until(&hub, || hub.busy("s1").is_empty()).await;
    assert_eq!(hub.next_due("s1"), None);
}

#[tokio::test]
async fn a_process_that_goes_away_takes_its_work_with_it() {
    let (hub, mut events, url) = hub().await;
    let (mut a, _) = connect(&url, &hub, "pricing", 3).await;
    send(&mut a, json!({ "type": "work", "items": [{ "kind": "request", "id": "GET /price" }], "next_due_ms": null })).await;
    until(&hub, || !hub.busy("s1").is_empty()).await;
    a.close(None).await.unwrap();
    until(&hub, || hub.busy("s1").is_empty()).await;
    let gone = HubEvent::Disconnected {
        session: "s1".into(),
        service: "pricing".into(),
        pid: 3,
    };
    while events.recv().await.unwrap() != gone {}
}

#[tokio::test]
async fn records_escapes_and_logs_are_passed_on_and_records_for_another_process_dropped() {
    let (hub, mut events, url) = hub().await;
    let (mut probe, _) = connect(&url, &hub, "cart", 5).await;
    let _connected = events.recv().await.unwrap();
    send(
        &mut probe,
        json!({ "type": "record", "origin": { "process": "service:pricing" },
        "body": { "kind": "request", "phase": "received", "method": "GET", "path": "/" } }),
    )
    .await;
    send(&mut probe, json!({ "type": "record", "origin": { "process": "service:cart", "trace_id": "a21624277586e6a45bcb144877366f07" },
        "body": { "kind": "request", "phase": "received", "method": "GET", "path": "/cart" } })).await;
    send(
        &mut probe,
        json!({ "type": "escaped", "api": "worker_threads.Worker" }),
    )
    .await;
    send(
        &mut probe,
        json!({ "type": "blocked", "host": "smtp.mail.test", "port": 587 }),
    )
    .await;
    send(
        &mut probe,
        json!({ "type": "log", "level": "info", "text": "hi" }),
    )
    .await;
    let HubEvent::Record {
        service, origin, ..
    } = events.recv().await.unwrap()
    else {
        panic!("a record")
    };
    assert_eq!(
        (service.as_str(), origin.process.as_str()),
        ("cart", "service:cart")
    );
    assert!(
        matches!(events.recv().await.unwrap(), HubEvent::Escaped { api, .. } if api == "worker_threads.Worker")
    );
    assert!(matches!(
        events.recv().await.unwrap(),
        HubEvent::Blocked { service, host, port: 587, .. }
            if service == "cart" && host == "smtp.mail.test"
    ));
    assert!(matches!(events.recv().await.unwrap(), HubEvent::Log { text, .. } if text == "hi"));
}

/// A stand-in probe that answers each clock.advance with `answer`.
fn answer_advances(mut probe: Probe, answer: impl Fn(&Value) -> Value + Send + 'static) {
    tokio::spawn(async move {
        while let Ok(command) = next(&mut probe).await {
            if command["type"] == "clock.advance" {
                let reply = answer(&command);
                send(&mut probe, reply).await;
            }
        }
    });
}

#[tokio::test]
async fn advance_moves_every_process_s_clock_together() {
    let (hub, _events, url) = hub().await;
    for (service, pid) in [("cart", 1), ("cart", 2), ("pricing", 3)] {
        let (probe, _) = connect(&url, &hub, service, pid).await;
        answer_advances(probe, |c| {
            json!({ "type": "reply", "id": c["id"],
                    "result": { "now_ms": c["to_ms"], "fired": 1, "pending": 0, "next_due_ms": null } })
        });
    }
    let moved = hub.advance("s1", START + 1000.0).await.unwrap();
    assert_eq!(moved.len(), 3);
    assert!(moved
        .iter()
        .all(|(_, _, c)| c.now_ms == START + 1000.0 && c.fired == 1));
    let (_late, welcome) = connect(&url, &hub, "pricing", 4).await;
    assert_eq!(
        welcome["now_ms"],
        json!(START + 1000.0),
        "a process that joins later starts where the clock is"
    );
}

#[tokio::test]
async fn a_probe_that_refuses_to_advance_is_a_tool_error() {
    let (hub, _events, url) = hub().await;
    let (probe, _) = connect(&url, &hub, "cart", 1).await;
    answer_advances(
        probe,
        |c| json!({ "type": "reply", "id": c["id"], "error": "to_ms is before the clock" }),
    );
    let e = hub.advance("s1", START - 1.0).await.unwrap_err();
    assert!(format!("{e:?}").contains("before the clock"), "{e:?}");
}

#[tokio::test]
async fn closing_a_session_disconnects_its_probes() {
    let (hub, _events, url) = hub().await;
    let (mut probe, _) = connect(&url, &hub, "cart", 1).await;
    hub.close("s1");
    assert!(next(&mut probe)
        .await
        .unwrap_err()
        .contains("session ended"));
    assert!(hub.advance("s1", START).await.is_err());
}

#[tokio::test]
async fn a_later_hello_from_the_same_process_replaces_its_connection() {
    // A launcher loaded the probe, then exec'd the service, which keeps
    // its pid: the service's own probe says hello again.
    let (hub, mut events, url) = hub().await;
    let (mut launcher, _) = connect(&url, &hub, "cart", 7).await;
    assert!(matches!(
        events.recv().await.unwrap(),
        HubEvent::Connected { pid: 7, .. }
    ));
    send(&mut launcher, json!({ "type": "work", "items": [{ "kind": "other", "id": "launching" }], "next_due_ms": null })).await;
    until(&hub, || !hub.idle("s1")).await;
    let (mut service, welcome) = connect(&url, &hub, "cart", 7).await;
    assert_eq!(welcome["type"], "welcome");
    assert!(
        next(&mut launcher).await.is_err(),
        "the earlier connection is closed"
    );
    assert!(
        matches!(
            events.recv().await.unwrap(),
            HubEvent::Connected { pid: 7, .. }
        ),
        "the replaced connection's end is not a disconnect"
    );
    // Until the new connection reports its work, the process is busy; the
    // launcher's work is gone with it.
    send(
        &mut service,
        json!({ "type": "work", "items": [], "next_due_ms": null }),
    )
    .await;
    until(&hub, || hub.idle("s1")).await;
    assert_eq!(
        hub.connected("s1").into_iter().collect::<Vec<_>>(),
        [Member::start("cart")]
    );
    drop(service);
    assert!(matches!(
        events.recv().await.unwrap(),
        HubEvent::Disconnected { pid: 7, .. }
    ));
}

#[tokio::test]
async fn an_advance_waiting_on_a_connection_that_is_replaced_is_a_tool_error() {
    let (hub, _events, url) = hub().await;
    let (mut launcher, _) = connect(&url, &hub, "cart", 7).await;
    let advancing = {
        let hub = hub.clone();
        tokio::spawn(async move { hub.advance("s1", START + 1000.0).await })
    };
    // The launcher has the command but execs before it answers.
    let command = next(&mut launcher).await.unwrap();
    assert_eq!(command["type"], "clock.advance");
    let (_service, welcome) = connect(&url, &hub, "cart", 7).await;
    assert_eq!(
        welcome["now_ms"], START,
        "the session's clock has not moved"
    );
    let result = advancing.await.unwrap();
    assert!(
        result
            .as_ref()
            .is_err_and(|e| e.to_string().contains("replaced")),
        "{result:?}"
    );
}

#[tokio::test]
async fn now_answers_after_every_work_report_sent_before_it() {
    let (hub, _events, url) = hub().await;
    let (mut probe, _) = connect(&url, &hub, "cart", 1).await;
    tokio::spawn(async move {
        let ask = next(&mut probe).await.unwrap();
        assert_eq!(ask["type"], "clock.now");
        // The probe flushes its work before it replies.
        send(
            &mut probe,
            json!({"type": "work", "items": [{"kind": "job", "id": "7"}], "next_due_ms": null}),
        )
        .await;
        let state = json!({"now_ms": START, "fired": 0, "pending": 2, "next_due_ms": START + 5.0});
        send(
            &mut probe,
            json!({"type": "reply", "id": ask["id"], "result": state}),
        )
        .await;
        std::future::pending::<()>().await;
    });
    let states = hub.now("s1").await.unwrap();
    assert_eq!(states.len(), 1);
    assert_eq!((states[0].0.as_str(), states[0].1), ("cart", 1));
    assert_eq!(states[0].2.pending, 2);
    assert_eq!(hub.busy("s1")[0].1.id, "7");
}

#[tokio::test]
async fn caught_up_waits_for_the_processes_of_that_service_alone() {
    let (hub, _events, url) = hub().await;
    let (mut cart, _) = connect(&url, &hub, "cart", 1).await;
    // Never answers, so waiting for it would take the hub's whole deadline.
    let (_pricing, _) = connect(&url, &hub, "pricing", 2).await;
    tokio::spawn(async move {
        let ask = next(&mut cart).await.unwrap();
        assert_eq!(ask["type"], "clock.now");
        send(
            &mut cart,
            json!({"type": "work", "items": [{"kind": "job", "id": "7"}], "next_due_ms": null}),
        )
        .await;
        let state = json!({"now_ms": START, "fired": 0, "pending": 0, "next_due_ms": null});
        send(
            &mut cart,
            json!({"type": "reply", "id": ask["id"], "result": state}),
        )
        .await;
        std::future::pending::<()>().await;
    });
    hub.caught_up("s1", "cart").await.unwrap();
    let busy = hub.busy("s1");
    let cart: Vec<_> = busy.iter().filter(|(s, _)| s == "cart").collect();
    assert_eq!(cart.len(), 1);
    assert_eq!(cart[0].1.id, "7");
}

#[tokio::test]
async fn each_worker_draws_random_numbers_of_its_own() {
    let (hub, _events, url) = hub().await;
    let (_web, web) = connect(&url, &hub, "cart", 1).await;
    let (_first, first) = connect_as(&url, &hub, Member::worker("cart", 0), 2).await;
    let (_second, second) = connect_as(&url, &hub, Member::worker("cart", 1), 3).await;
    // The service's start keeps the world's seed. Were a worker's the same,
    // both would make the same ids, and a row of one refuse the other's.
    assert_eq!(web["seed"], 7);
    assert_ne!(first["seed"], web["seed"]);
    assert_ne!(second["seed"], web["seed"]);
    assert_ne!(first["seed"], second["seed"]);
    // The same in each run.
    let (_again, again) = connect_as(&url, &hub, Member::worker("cart", 0), 4).await;
    assert_eq!(again["seed"], first["seed"]);
}
