//! The OTLP receiver, fed what real exporters sent (`tests/otlp/README.md`)
//! over real HTTP.

use plumb_protocol::timeline::{SpanKind, SpanStatusCode};
use plumb_protocol::validate::{errors, Schema};
use plumb_service::otlp::{Receiver, Span, MAX_BODY, OVERRIDES};
use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::mpsc::UnboundedReceiver;

const PROTOBUF: &str = "application/x-protobuf";
const JSON: &str = "application/json";
const TRACE: &str = "e57fce2c132181f13b920beb08962d01";
const ACTION: &str = "4c379aa17da9771c";

/// POSTs `body` to `url`'s traces, as an exporter does, and returns the
/// response's status and the rest of it.
async fn export(url: &str, headers: &str, body: &[u8]) -> (u16, String) {
    let (host, path) = url
        .strip_prefix("http://")
        .unwrap()
        .split_once('/')
        .unwrap();
    let mut stream = TcpStream::connect(host).await.unwrap();
    let head = format!(
        "POST /{path}/v1/traces HTTP/1.1\r\nhost: {host}\r\nconnection: close\r\n\
         content-length: {}\r\n{headers}\r\n\r\n",
        body.len()
    );
    stream.write_all(head.as_bytes()).await.unwrap();
    // The receiver may answer, and close, before it has read a refused body.
    let _ = stream.write_all(body).await;
    let mut answer = Vec::new();
    let _ = stream.read_to_end(&mut answer).await;
    let answer = String::from_utf8_lossy(&answer).into_owned();
    let status = answer.split(' ').nth(1).unwrap_or("0").parse().unwrap();
    (status, answer)
}

fn typed(kind: &str) -> String {
    format!("content-type: {kind}")
}

fn gzipped(kind: &str) -> String {
    format!("content-type: {kind}\r\ncontent-encoding: gzip")
}

/// The spans that have arrived since it was last asked.
fn take(spans: &mut UnboundedReceiver<Span>) -> Vec<Span> {
    std::iter::from_fn(|| spans.try_recv().ok()).collect()
}

#[tokio::test]
async fn a_python_services_spans_arrive_under_the_action_that_led_to_them() {
    let receiver = Receiver::start().await.unwrap();
    let (_run, mut seen) = receiver.open("r-1");
    let url = receiver.endpoint("r-1", "pricing");
    let body = include_bytes!("otlp/python.bin");
    let (status, answer) = export(&url, &typed(PROTOBUF), body).await;
    assert_eq!(status, 200, "{answer}");
    assert!(answer.contains("content-type: application/x-protobuf"));

    let spans = take(&mut seen);
    let [query, quote] = &spans[..] else {
        panic!("two spans: {spans:#?}")
    };
    assert_eq!(quote.service, "pricing");
    assert_eq!(quote.origin.process, "service:pricing");
    assert_eq!(quote.origin.trace_id.as_deref(), Some(TRACE));
    assert_eq!(quote.origin.parent_span_id.as_deref(), Some(ACTION));
    assert_eq!(quote.body.name, "POST /quote");
    assert_eq!(quote.body.kind, SpanKind::Server);
    let status = quote.body.status.as_ref().unwrap();
    assert_eq!(status.code, SpanStatusCode::Error);
    assert_eq!(status.message.as_deref(), Some("no such tier"));
    assert_eq!(
        json!(quote.body.attributes),
        json!({
            "http.request.method": "POST",
            "url.path": "/quote",
            "http.response.status_code": 500,
            "ratio": 0.5,
            "cached": false,
            "codes": "[\"SPRING20\",\"X\"]",
        })
    );
    let bounds = |s: &Span| -> (u64, u64) {
        (
            s.body.start_unix_nano.parse().unwrap(),
            s.body.end_unix_nano.parse().unwrap(),
        )
    };
    assert!(bounds(quote).0 <= bounds(query).0 && bounds(query).1 <= bounds(quote).1);

    assert_eq!(query.body.name, "SELECT discount_tiers");
    assert_eq!(query.body.kind, SpanKind::Client);
    assert_eq!(query.body.status, None);
    assert_eq!(query.origin.parent_span_id, quote.origin.span_id);
}

#[tokio::test]
async fn json_and_gzip_say_the_same() {
    let receiver = Receiver::start().await.unwrap();
    let (_run, mut seen) = receiver.open("r-1");
    let url = receiver.endpoint("r-1", "cart");
    let exports: [(String, &[u8]); 3] = [
        (typed(JSON), include_bytes!("otlp/node.json")),
        (gzipped(JSON), include_bytes!("otlp/node.json.gz")),
        (gzipped(PROTOBUF), include_bytes!("otlp/node.bin.gz")),
    ];
    for (headers, body) in exports {
        let (status, answer) = export(&url, &headers, body).await;
        assert_eq!(status, 200, "{answer}");
        let spans = take(&mut seen);
        let [discount, put] = &spans[..] else {
            panic!("two spans for {headers}: {spans:#?}")
        };
        assert_eq!(put.origin.trace_id.as_deref(), Some(TRACE));
        assert_eq!(put.origin.parent_span_id.as_deref(), Some(ACTION));
        assert_eq!(put.body.kind, SpanKind::Server);
        assert_eq!(
            json!(put.body.attributes),
            json!({
                "http.request.method": "PUT",
                "url.path": "/api/cart",
                "http.response.status_code": 200,
                "ratio": 0.5,
                "codes": "[\"A\"]",
            })
        );
        assert_eq!(discount.origin.parent_span_id, put.origin.span_id);
        assert_eq!(discount.body.kind, SpanKind::Internal);
        assert_eq!(discount.body.attributes, None);
    }
}

#[tokio::test]
async fn each_run_hears_only_its_own_spans_and_none_once_closed() {
    let receiver = Receiver::start().await.unwrap();
    let (one, mut first) = receiver.open("r-1");
    let (_two, mut second) = receiver.open("r-2");
    let body = include_bytes!("otlp/node.json");
    let send = |run: &'static str| {
        let url = receiver.endpoint(run, "cart");
        async move { export(&url, &typed(JSON), body).await.0 }
    };
    assert_eq!(send("r-1").await, 200);
    assert_eq!((take(&mut first).len(), take(&mut second).len()), (2, 0));
    drop(one);
    // Dropped, and accepted: a refusal would only fill the service's log.
    assert_eq!(send("r-1").await, 200);
    assert_eq!(send("r-2").await, 200);
    assert_eq!((take(&mut first).len(), take(&mut second).len()), (0, 2));
}

#[tokio::test]
async fn a_body_that_is_not_otlp_is_refused_and_says_why() {
    let receiver = Receiver::start().await.unwrap();
    let (_run, mut seen) = receiver.open("r-1");
    let url = receiver.endpoint("r-1", "cart");
    for (headers, body, status) in [
        (typed(PROTOBUF), &b"\xff\xff\xff"[..], 400),
        (typed(JSON), b"{\"resourceSpans\": 3}", 400),
        (gzipped(JSON), b"not gzip", 400),
        (typed("text/plain"), b"hello", 415),
        (
            format!("{}\r\ncontent-encoding: br", typed(JSON)),
            b"{}",
            415,
        ),
    ] {
        let (got, answer) = export(&url, &headers, body).await;
        assert_eq!(got, status, "{headers}: {answer}");
        // Refused in the form it was sent in, if that is one of OTLP's.
        let kind = headers
            .lines()
            .next()
            .unwrap()
            .replace("text/plain", "text/plain; charset=utf-8");
        assert!(answer.contains(&kind), "{headers}: {answer}");
        let why = answer.split("\r\n\r\n").nth(1).unwrap_or_default();
        assert!(!why.is_empty(), "{headers}: {answer}");
    }
    for bad in [
        url.replace("/otlp/", "/other/"),
        url.replace("cart", "Not%20one"),
    ] {
        assert_eq!(export(&bad, &typed(JSON), b"{}").await.0, 404, "{bad}");
    }
    assert_eq!(take(&mut seen).len(), 0);
}

#[tokio::test]
async fn a_body_too_large_is_refused_even_when_it_is_small_on_the_wire() {
    let receiver = Receiver::start().await.unwrap();
    let (_run, _spans) = receiver.open("r-1");
    let url = receiver.endpoint("r-1", "cart");
    let spaces = vec![b' '; MAX_BODY + 1];
    assert_eq!(export(&url, &typed(JSON), &spaces).await.0, 413);
    let mut small = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    std::io::Write::write_all(&mut small, &spaces).unwrap();
    let small = small.finish().unwrap();
    assert!(small.len() < MAX_BODY / 50);
    assert_eq!(export(&url, &gzipped(JSON), &small).await.0, 413);
}

#[tokio::test]
async fn a_span_with_no_real_ids_is_left_out_and_the_rest_are_kept() {
    let receiver = Receiver::start().await.unwrap();
    let (_run, mut seen) = receiver.open("r-1");
    let span = |trace: &str, id: &str, parent: &str| {
        json!({"traceId": trace, "spanId": id, "parentSpanId": parent, "name": "s",
               "startTimeUnixNano": 1, "endTimeUnixNano": "18446744073709551615"})
    };
    let body = json!({"resourceSpans": [{"scopeSpans": [{"spans": [
        span("", "3647194e79c28ce1", ""),
        span(TRACE, "0000000000000000", ""),
        span(&TRACE.to_uppercase(), "3647194E79C28CE1", "0000000000000000"),
    ]}]}]});
    let url = receiver.endpoint("r-1", "cart");
    let (status, answer) = export(&url, &typed(JSON), body.to_string().as_bytes()).await;
    assert_eq!(status, 200, "{answer}");
    assert!(answer.contains("\"rejectedSpans\":\"2\""), "{answer}");
    let spans = take(&mut seen);
    assert_eq!(spans.len(), 1, "{spans:#?}");
    assert_eq!(spans[0].origin.trace_id.as_deref(), Some(TRACE));
    assert_eq!(spans[0].origin.span_id.as_deref(), Some("3647194e79c28ce1"));
    assert_eq!(spans[0].origin.parent_span_id, None);
    assert_eq!(spans[0].body.start_unix_nano, "1");
    assert_eq!(spans[0].body.end_unix_nano, "18446744073709551615");
}

#[tokio::test]
async fn a_services_sdk_is_told_to_send_every_sampled_span_at_once() {
    let receiver = Receiver::start().await.unwrap();
    let vars = receiver.variables("r-1", "cart");
    let get = |name: &str| vars.get(name).map(String::as_str);
    let endpoint = receiver.endpoint("r-1", "cart");
    assert!(endpoint.ends_with("/otlp/r-1/cart"), "{endpoint}");
    assert_eq!(get("OTEL_EXPORTER_OTLP_ENDPOINT"), Some(&endpoint[..]));
    assert_eq!(get("OTEL_EXPORTER_OTLP_PROTOCOL"), Some("http/protobuf"));
    assert_eq!(get("OTEL_TRACES_EXPORTER"), Some("otlp"));
    assert_eq!(get("OTEL_TRACES_SAMPLER"), Some("parentbased_always_on"));
    assert_eq!(get("OTEL_BSP_MAX_EXPORT_BATCH_SIZE"), Some("1"));
    assert_eq!(get("OTEL_METRICS_EXPORTER"), Some("none"));
    assert_eq!(get("OTEL_LOGS_EXPORTER"), Some("none"));
    // What would override them, if Plumb's own environment had it.
    for name in OVERRIDES {
        assert!(!vars.contains_key(name), "{name}");
    }
}

#[tokio::test]
async fn every_span_fits_the_timelines_schema() {
    let receiver = Receiver::start().await.unwrap();
    let (_run, mut seen) = receiver.open("r-1");
    let value = |key: &str, value| json!({"key": key, "value": value});
    let body = json!({"resourceSpans": [{"scopeSpans": [{"spans": [{
        "traceId": TRACE, "spanId": "3647194e79c28ce1", "kind": 9,
        "attributes": [
            value("list", json!({"arrayValue": {"values": [{"intValue": "1"}, {"stringValue": "a"}]}})),
            value("map", json!({"kvlistValue": {"values": [value("k", json!({"boolValue": true}))]}})),
            value("bytes", json!({"bytesValue": "AP8="})),
            value("safe", json!({"intValue": "9007199254740991"})),
            value("big", json!({"intValue": "-9223372036854775808"})),
            value("nan", json!({"doubleValue": "NaN"})),
            value("none", json!({})),
            {"key": "missing"},
        ],
    }]}]}]});
    let url = receiver.endpoint("r-1", "cart");
    let sent = export(&url, &typed(JSON), body.to_string().as_bytes()).await;
    assert_eq!(sent.0, 200, "{}", sent.1);
    let span = take(&mut seen).remove(0);
    let attributes = json!({
        "list": "[1,\"a\"]",
        "map": "{\"k\":true}",
        "bytes": "AP8=",
        "safe": 9007199254740991_i64,
        "big": "-9223372036854775808",
        "nan": "NaN",
    });
    assert_eq!(json!(span.body.attributes), attributes);
    let event = json!({"run": "r-1", "seq": 0, "t": 0, "stream": "span",
                       "origin": span.origin, "body": span.body});
    let wrong = errors(Schema::Timeline, "Event", &event);
    assert!(wrong.is_empty(), "{wrong:?} in {event}");
}
