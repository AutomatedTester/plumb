//! The gate between services: every call passes through it, traced and
//! recorded, answered by the service when it is in the slice and by the
//! world when it is not.

use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};

use plumb_protocol::{
    timeline::{trace_context, AnsweredBy, NetworkPhase},
    world::{
        Fixture, FixtureResponse, RequestMatch, Tape, TapeEntry, TapeRequest, TapeResponse,
        TapeStatus, World,
    },
};
use plumb_world::{
    gate::Mode,
    services::{Failure, Options, Outgoing, Service, ServiceGate, Step},
};
use serde_json::json;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};

const CART: &str = "cart";
const PRICING: &str = "pricing";

/// A service that answers every request with `body` and keeps the requests
/// it got.
async fn service(body: &'static str) -> (u16, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let got = Arc::new(Mutex::new(Vec::new()));
    let seen = got.clone();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let seen = seen.clone();
            tokio::spawn(async move {
                let text = read_message(&mut stream).await;
                seen.lock().unwrap().push(text);
                let answer = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\nset-cookie: a=1\r\n\
                     set-cookie: b=2\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                stream.write_all(answer.as_bytes()).await.unwrap();
            });
        }
    });
    (port, got)
}

/// One HTTP message with an optional `content-length` body.
async fn read_message(stream: &mut TcpStream) -> String {
    let mut text = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        let n = stream.read(&mut chunk).await.unwrap();
        text.extend_from_slice(&chunk[..n]);
        let so_far = String::from_utf8_lossy(&text).to_lowercase();
        if let Some(end) = so_far.find("\r\n\r\n") {
            let length: usize = so_far
                .split("content-length: ")
                .nth(1)
                .and_then(|r| r.split("\r\n").next()?.parse().ok())
                .unwrap_or(0);
            if text.len() >= end + 4 + length {
                break;
            }
        }
        if n == 0 {
            break;
        }
    }
    String::from_utf8(text).unwrap()
}

/// What a caller got: the whole response, or an empty string when the
/// connection closed without one.
async fn call(url: &str, method: &str, path: &str, headers: &str, body: &str) -> String {
    let addr = url.strip_prefix("http://").unwrap().trim_end_matches('/');
    let mut stream = TcpStream::connect(addr).await.unwrap();
    let request = format!(
        "{method} {path} HTTP/1.1\r\nhost: {addr}\r\n{headers}content-length: {}\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut out = String::new();
    let _ = stream.read_to_string(&mut out).await;
    out
}

type Steps = Arc<Mutex<Vec<Step>>>;

/// A gate over cart (in the slice) and pricing (as given).
async fn gate(
    world: World,
    mode: Mode,
    tape: Option<Tape>,
    pricing: Service,
) -> (ServiceGate, Steps) {
    let steps: Steps = Arc::default();
    let sink = steps.clone();
    let gate = ServiceGate::start(
        Options {
            world,
            mode,
            tape,
            tape_path: Some("app/tapes/t.json".into()),
            root: std::env::temp_dir(),
            services: BTreeMap::from([
                (
                    CART.into(),
                    Service {
                        port: 1,
                        in_slice: true,
                    },
                ),
                (PRICING.into(), pricing),
            ]),
            code: Some(format!("sha256:{}", "ab".repeat(32))),
        },
        Arc::new(move |step| sink.lock().unwrap().push(step)),
    )
    .await
    .unwrap();
    (gate, steps)
}

fn entry(method: &str, url: &str, body: &str) -> TapeEntry {
    TapeEntry {
        provenance: None,
        request: TapeRequest {
            method: method.into(),
            url: url.into(),
            headers: None,
            body: None,
            encoding: None,
        },
        response: TapeResponse {
            status: 200,
            headers: None,
            body: Some(body.into()),
            encoding: None,
        },
    }
}

#[tokio::test]
async fn a_call_to_a_service_in_the_slice_reaches_it_and_is_recorded_in_its_trace() {
    let (port, got) = service(r#"{"total":40}"#).await;
    let live = Service {
        port,
        in_slice: true,
    };
    let (gate, steps) = gate(World::default(), Mode::Replay, None, live).await;
    let trace = trace_context(0, "a1");
    let answer = call(
        &gate.url(CART, PRICING).unwrap(),
        "POST",
        "/quote?x=1",
        &format!(
            "traceparent: {}\r\ncontent-type: application/json\r\n",
            trace.traceparent()
        ),
        r#"{"lines":[]}"#,
    )
    .await;
    assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
    assert!(answer.ends_with(r#"{"total":40}"#), "{answer}");
    assert_eq!(answer.matches("set-cookie:").count(), 2, "{answer}");

    let request = got.lock().unwrap()[0].clone();
    assert!(request.starts_with("POST /quote?x=1 HTTP/1.1"), "{request}");
    assert!(
        request.contains(&format!("traceparent: {}", trace.traceparent())),
        "{request}"
    );
    assert!(
        request.contains(&format!("host: localhost:{port}")),
        "{request}"
    );
    assert!(request.ends_with(r#"{"lines":[]}"#), "{request}");

    let steps = steps.lock().unwrap().clone();
    assert_eq!(steps.len(), 2, "{steps:?}");
    for step in &steps {
        assert_eq!(step.origin.process, "service:cart");
        assert_eq!(step.origin.trace_id.as_deref(), Some(&*trace.trace_id));
        assert_eq!(step.request, "w1");
        assert_eq!(step.url, "http://pricing/quote?x=1");
        assert_eq!(step.method, "POST");
        assert_eq!(step.answered_by, None);
    }
    assert_eq!(steps[0].phase, NetworkPhase::Request);
    assert_eq!(steps[0].body.as_deref(), Some(&br#"{"lines":[]}"#[..]));
    assert_eq!(steps[1].phase, NetworkPhase::Response);
    assert_eq!(steps[1].status, Some(200));
    assert_eq!(steps[1].mime_type.as_deref(), Some("application/json"));
    assert_eq!(steps[1].body.as_deref(), Some(&br#"{"total":40}"#[..]));
    assert!(gate.open_calls().is_empty());
    let report = gate.stop().await;
    assert!(report.recorded.is_empty() && report.refused.is_empty());
}

#[tokio::test]
async fn a_call_to_a_service_outside_the_slice_is_answered_by_the_world_or_refused() {
    let world = World {
        fixtures: Some(BTreeMap::from([(
            "products".into(),
            Fixture {
                matches: RequestMatch {
                    method: None,
                    url: "http://pricing/products".into(),
                },
                response: FixtureResponse {
                    status: Some(203),
                    json: Some(json!({"products": []})),
                    ..Default::default()
                },
            },
        )])),
        ..Default::default()
    };
    let tape = Tape {
        version: 1,
        test: "t".into(),
        recorded_at: "2026-12-21T10:00:00Z".into(),
        entries: vec![entry("POST", "http://pricing/quote", "taped")],
    };
    let away = Service {
        port: 1,
        in_slice: false,
    };
    let (gate, steps) = gate(world, Mode::Replay, Some(tape), away).await;
    let url = gate.url(CART, PRICING).unwrap();
    let answer = call(&url, "GET", "/products", "", "").await;
    assert!(
        answer.starts_with("HTTP/1.1 203") && answer.ends_with(r#"{"products":[]}"#),
        "{answer}"
    );
    assert!(
        answer.contains("content-type: application/json"),
        "{answer}"
    );
    let answer = call(&url, "POST", "/quote", "", "{}").await;
    assert!(
        answer.starts_with("HTTP/1.1 200") && answer.ends_with("taped"),
        "{answer}"
    );
    // The tape's one entry is used up: nothing answers the second.
    assert_eq!(call(&url, "POST", "/quote", "", "{}").await, "");

    let steps = steps.lock().unwrap().clone();
    let phases: Vec<_> = steps
        .iter()
        .map(|s| (s.request.as_str(), s.phase))
        .collect();
    assert_eq!(
        phases,
        [
            ("w1", NetworkPhase::Request),
            ("w1", NetworkPhase::Response),
            ("w2", NetworkPhase::Request),
            ("w2", NetworkPhase::Response),
            ("w3", NetworkPhase::Request),
            ("w3", NetworkPhase::Refused),
        ]
    );
    assert_eq!(
        steps[1].answered_by,
        Some(AnsweredBy::Fixture {
            name: "products".into()
        })
    );
    assert_eq!(
        steps[3].answered_by,
        Some(AnsweredBy::Tape {
            tape: "app/tapes/t.json".into(),
            entry: 0
        })
    );
    // A call with no traceparent has a process and no trace.
    assert_eq!(steps[0].origin.trace_id, None);
    let report = gate.stop().await;
    assert_eq!(report.refused, ["POST http://pricing/quote"]);
    assert!(report.tool_errors.is_empty(), "{report:?}");
}

#[tokio::test]
async fn recording_tapes_each_answer_with_the_service_that_gave_it() {
    let (port, _) = service("{}").await;
    let away = Service {
        port,
        in_slice: false,
    };
    let (gate, steps) = gate(World::default(), Mode::Record, None, away).await;
    let url = gate.url(CART, PRICING).unwrap();
    call(
        &url,
        "POST",
        "/quote",
        "content-type: application/json\r\nauthorization: x\r\n",
        "{\"a\":1}",
    )
    .await;
    let report = gate.stop().await;
    assert_eq!(report.recorded.len(), 1);
    let entry = &report.recorded[0];
    assert_eq!(entry.request.url, "http://pricing/quote");
    assert_eq!(entry.request.body.as_deref(), Some("{\"a\":1}"));
    let headers: Vec<_> = entry.request.headers.as_ref().unwrap().keys().collect();
    assert_eq!(headers, ["content-type"]);
    assert_eq!(entry.response.body.as_deref(), Some("{}"));
    let headers = entry.response.headers.as_ref().unwrap();
    assert!(headers.contains_key("set-cookie") && !headers.contains_key("content-length"));
    let provenance = entry.provenance.as_ref().unwrap();
    assert_eq!(provenance.service, PRICING);
    assert_eq!(provenance.status, TapeStatus::Provisional);
    assert_eq!(steps.lock().unwrap()[1].answered_by, None);
}

#[tokio::test]
async fn a_service_that_cannot_be_reached_fails_the_call() {
    let gone = Service {
        port: 1,
        in_slice: true,
    };
    let (gate, steps) = gate(World::default(), Mode::Record, None, gone).await;
    assert_eq!(
        call(&gate.url(CART, PRICING).unwrap(), "GET", "/quote", "", "").await,
        ""
    );
    let steps = steps.lock().unwrap().clone();
    assert_eq!(steps[1].phase, NetworkPhase::Error);
    assert!(
        steps[1].error.as_deref().unwrap().contains("refused"),
        "{steps:?}"
    );
    // The service's failure, not Plumb's.
    let report = gate.stop().await;
    assert!(report.tool_errors.is_empty() && report.incomplete.is_empty());
}

#[tokio::test]
async fn plumb_sends_a_request_in_at_the_edge() {
    let (port, got) = service("[1]").await;
    let live = Service {
        port,
        in_slice: true,
    };
    // A fixture that fits is not asked: the request is for the service.
    let world = World {
        fixtures: Some(BTreeMap::from([(
            "all".into(),
            Fixture {
                matches: RequestMatch {
                    method: None,
                    url: "http://*".into(),
                },
                response: FixtureResponse::default(),
            },
        )])),
        ..Default::default()
    };
    let (gate, steps) = gate(world, Mode::Record, None, live).await;
    let trace = trace_context(0, "a1");
    let send = |service: &str| Outgoing {
        service: service.into(),
        method: "POST".into(),
        path: "/quote".into(),
        headers: vec![("x-one".into(), "1".into())],
        body: b"{}".to_vec(),
        trace: trace.clone(),
    };
    let answer = gate.send(send(PRICING)).await.unwrap();
    assert_eq!((answer.status, &answer.body[..]), (200, &b"[1]"[..]));
    assert_eq!(
        answer
            .headers
            .iter()
            .filter(|(k, _)| k == "set-cookie")
            .count(),
        2
    );
    let request = got.lock().unwrap()[0].clone();
    assert!(
        request.contains(&format!("traceparent: {}", trace.traceparent())),
        "{request}"
    );
    assert!(request.contains("x-one: 1"), "{request}");
    assert_eq!(gate.send(send(CART)).await.unwrap_err(), Failure::Refused);
    let steps = steps.lock().unwrap().clone();
    assert_eq!(steps[0].origin.process, "plumb");
    assert_eq!(steps[0].origin.span_id.as_deref(), Some(&*trace.span_id));
    assert_eq!(steps.len(), 4);
    // Never taped, even while recording.
    assert!(gate.stop().await.recorded.is_empty());
}

#[tokio::test]
async fn a_call_is_open_until_it_is_answered_or_its_caller_goes_away() {
    // A service that accepts and never answers.
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let live = Service {
        port: listener.local_addr().unwrap().port(),
        in_slice: true,
    };
    let (gate, steps) = gate(World::default(), Mode::Replay, None, live).await;
    let mut changes = gate.changes();
    let url = gate.url(CART, PRICING).unwrap();
    let calling = tokio::spawn(async move { call(&url, "GET", "/quote", "", "").await });
    let open = loop {
        let open = gate.open_calls();
        if !open.is_empty() {
            break open;
        }
        changes.changed().await.unwrap();
    };
    assert_eq!(
        (open[0].from.as_str(), open[0].to.as_str()),
        (CART, PRICING)
    );
    assert_eq!(open[0].url, "http://pricing/quote");
    calling.abort();
    while !gate.open_calls().is_empty() {
        changes.changed().await.unwrap();
    }
    let steps = steps.lock().unwrap().clone();
    assert_eq!(steps[1].phase, NetworkPhase::Error, "{steps:?}");
    assert!(steps[1].error.as_deref().unwrap().contains("gave up"));
}
