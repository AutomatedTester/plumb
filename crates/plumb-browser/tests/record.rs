//! Recording browser events into a timeline.

mod support;

use std::sync::Arc;

use plumb_browser::{
    bidi::BidiEvent,
    record::{self, Recorder},
    BrowserSession,
};
use plumb_protocol::{timeline::Stream, tool::ToolError};
use serde_json::{json, Value};
use support::{launch, serve, within, Appended, FakeTimeline};
use tokio::sync::broadcast;

fn event(method: &str, params: Value) -> BidiEvent {
    BidiEvent {
        method: method.into(),
        params,
    }
}

fn request(id: &str, url: &str) -> Value {
    json!({"request": id, "method": "GET", "url": url, "headers": [], "cookies": []})
}

#[tokio::test]
async fn network_and_log_events_become_timeline_events_with_the_current_cause() {
    let (tx, rx) = broadcast::channel(16);
    let timeline = Arc::new(FakeTimeline::default());
    let recorder = Recorder::start(rx, timeline.clone());

    recorder.set_cause(Some("a1".into()));
    tx.send(event(
        "network.beforeRequestSent",
        json!({"context": "c", "request": request("r1", "http://x/"), "timestamp": 1}),
    ))
    .unwrap();
    tx.send(event(
        "network.responseCompleted",
        json!({"context": "c", "request": request("r1", "http://x/"),
               "response": {"url": "http://x/", "status": 200, "mimeType": "text/html"}}),
    ))
    .unwrap();
    tx.send(event(
        "network.fetchError",
        json!({"context": "c", "request": request("r2", "http://y/"),
               "errorText": "net::ERR_CONNECTION_REFUSED"}),
    ))
    .unwrap();
    tx.send(event(
        "log.entryAdded",
        json!({"type": "console", "method": "warn", "level": "warn", "text": "careful",
               "source": {"realm": "r"}, "args": [], "timestamp": 2}),
    ))
    .unwrap();
    tx.send(event("script.message", json!({"channel": "plumb.probe"})))
        .unwrap();
    within(recorder.stop()).await.unwrap();

    let a1 = Some("a1".to_owned());
    assert_eq!(
        timeline.events(),
        vec![
            Appended {
                stream: Stream::Network,
                cause: a1.clone(),
                body: json!({"phase": "request", "request": "r1", "method": "GET", "url": "http://x/"}),
            },
            Appended {
                stream: Stream::Network,
                cause: a1.clone(),
                body: json!({"phase": "response", "request": "r1", "method": "GET", "url": "http://x/",
                             "status": 200, "mime_type": "text/html"}),
            },
            Appended {
                stream: Stream::Network,
                cause: a1.clone(),
                body: json!({"phase": "error", "request": "r2", "method": "GET", "url": "http://y/",
                             "error": "net::ERR_CONNECTION_REFUSED"}),
            },
            Appended {
                stream: Stream::Log,
                cause: a1,
                body: json!({"level": "warn", "text": "careful", "source": "console"}),
            },
        ]
    );
}

#[tokio::test]
async fn javascript_errors_are_logged_as_errors_without_a_cause() {
    let (tx, rx) = broadcast::channel(16);
    let timeline = Arc::new(FakeTimeline::default());
    let recorder = Recorder::start(rx, timeline.clone());
    tx.send(event(
        "log.entryAdded",
        json!({"type": "javascript", "level": "error", "text": "Uncaught boom",
               "source": {"realm": "r"}, "timestamp": 2}),
    ))
    .unwrap();
    within(recorder.stop()).await.unwrap();
    assert_eq!(
        timeline.events(),
        vec![Appended {
            stream: Stream::Log,
            cause: None,
            body: json!({"level": "error", "text": "Uncaught boom", "source": "javascript"}),
        }]
    );
}

#[tokio::test]
async fn frames_are_stored_as_blobs_and_referenced_by_hash() {
    let (_tx, rx) = broadcast::channel(16);
    let timeline = Arc::new(FakeTimeline::default());
    let recorder = Recorder::start(rx, timeline.clone());
    recorder.set_cause(Some("a2".into()));
    let seq = recorder.frame(b"\x89PNG fake").unwrap();
    within(recorder.stop()).await.unwrap();
    assert_eq!(seq, 0);
    assert_eq!(
        timeline.blobs.lock().unwrap().clone(),
        vec![b"\x89PNG fake".to_vec()]
    );
    assert_eq!(
        timeline.events(),
        vec![Appended {
            stream: Stream::Frame,
            cause: Some("a2".into()),
            body: json!({"blob": format!("sha256:{:064x}", 1), "media_type": "image/png"}),
        }]
    );
}

#[tokio::test]
async fn stop_reports_the_first_failure_to_write() {
    let (tx, rx) = broadcast::channel(16);
    let timeline = Arc::new(FakeTimeline::default());
    *timeline.fail_with.lock().unwrap() = Some("disk full".into());
    let recorder = Recorder::start(rx, timeline.clone());
    tx.send(event(
        "log.entryAdded",
        json!({"type": "console", "level": "info", "text": "x", "source": {"realm": "r"}}),
    ))
    .unwrap();
    assert_eq!(
        within(recorder.stop()).await,
        Err(ToolError::Internal("disk full".into()))
    );
}

#[tokio::test]
async fn a_real_page_load_records_its_network_and_console_output() {
    let Some(browser) = launch().await else {
        return;
    };
    let timeline = Arc::new(FakeTimeline::default());
    let recorder = Recorder::start(browser.bidi().events(), timeline.clone());
    within(record::subscribe(browser.bidi(), browser.context()))
        .await
        .unwrap();
    let url = serve("<script>console.info('hello from the page')</script>").await;
    within(browser.navigate(&url)).await.unwrap();
    // The navigation's own reply can arrive before its events, so capture
    // a frame through the same connection to put a marker after them.
    let png = within(browser.capture_frame()).await.unwrap();
    recorder.frame(&png).unwrap();
    within(recorder.stop()).await.unwrap();

    let events = timeline.events();
    let bodies = |stream| {
        events
            .iter()
            .filter(|e| e.stream == stream)
            .map(|e| e.body.clone())
            .collect::<Vec<_>>()
    };
    let network = bodies(Stream::Network);
    assert!(
        network
            .iter()
            .any(|b| b["phase"] == "request" && b["url"] == url.as_str()),
        "{network:?}"
    );
    assert!(
        network
            .iter()
            .any(|b| b["phase"] == "response" && b["status"] == 200),
        "{network:?}"
    );
    assert_eq!(
        bodies(Stream::Log),
        vec![json!({"level": "info", "text": "hello from the page", "source": "console"})]
    );
    assert_eq!(bodies(Stream::Frame).len(), 1);
    within(browser.close()).await.unwrap();
}
