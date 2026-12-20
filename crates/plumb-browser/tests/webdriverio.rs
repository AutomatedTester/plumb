//! The plan's done check for the BiDi endpoint: an unchanged WebdriverIO
//! script in BiDi mode, pointed at Plumb, completes against a sample page,
//! and its run's timeline holds its commands, network, logs and frames.
//!
//! WebdriverIO starts its session over classic WebDriver HTTP and then
//! opens the BiDi socket it is given, so this also covers the endpoint's
//! classic passthrough. Needs `npm ci --prefix tests/wdio` in this crate.

mod support;

use std::{path::PathBuf, process::Stdio};

use plumb_protocol::timeline::Stream;
use serde_json::{json, Value};
use support::{endpoint, serve, within};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    process::Command,
};

fn wdio_dir() -> Option<PathBuf> {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/wdio");
    if dir.join("node_modules/webdriverio").is_dir() {
        return Some(dir);
    }
    assert!(
        std::env::var_os("PLUMB_REQUIRE_BROWSER").is_none(),
        "PLUMB_REQUIRE_BROWSER is set but WebdriverIO is not installed: run npm ci --prefix {}",
        dir.display()
    );
    eprintln!("skipped: WebdriverIO is not installed in {}", dir.display());
    None
}

/// One plain HTTP/1.1 request, as any WebDriver client would send it.
async fn http(
    addr: std::net::SocketAddr,
    method: &str,
    path: &str,
    body: Option<Value>,
) -> (u16, Value) {
    http_with(addr, method, path, body, &[]).await
}

/// Like [`http`], with extra headers; a `host` header replaces the default.
async fn http_with(
    addr: std::net::SocketAddr,
    method: &str,
    path: &str,
    body: Option<Value>,
    headers: &[(&str, &str)],
) -> (u16, Value) {
    let mut tcp = TcpStream::connect(addr).await.unwrap();
    let body = body.map(|b| b.to_string()).unwrap_or_default();
    let host = headers
        .iter()
        .find(|(name, _)| *name == "host")
        .map_or_else(|| addr.to_string(), |(_, value)| (*value).to_owned());
    let extra: String = headers
        .iter()
        .filter(|(name, _)| *name != "host")
        .map(|(name, value)| format!("{name}: {value}\r\n"))
        .collect();
    let request = format!(
        "{method} {path} HTTP/1.1\r\nhost: {host}\r\n{extra}content-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
    );
    tcp.write_all(request.as_bytes()).await.unwrap();
    let mut response = Vec::new();
    tcp.read_to_end(&mut response).await.unwrap();
    let response = String::from_utf8(response).unwrap();
    let status = response[9..12].parse().unwrap();
    let body = response.split_once("\r\n\r\n").unwrap().1;
    (status, serde_json::from_str(body).unwrap_or(Value::Null))
}

#[tokio::test]
async fn an_unchanged_webdriverio_script_runs_through_plumb_and_is_recorded() {
    let Some(dir) = wdio_dir() else { return };
    let Some((endpoint, timeline)) = endpoint().await else {
        return;
    };
    let url = serve(
        "<title>Plumb check</title><h1>Hello from Plumb</h1>\
         <button onclick=\"console.log('clicked')\">Go</button>",
    )
    .await;
    let addr = endpoint.local_addr();
    let output = within(
        Command::new("node")
            .arg("session.mjs")
            .arg(addr.ip().to_string())
            .arg(addr.port().to_string())
            .arg(&url)
            .current_dir(&dir)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .output(),
    )
    .await
    .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success(),
        "WebdriverIO failed:\n{stdout}\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let seen: Value = serde_json::from_str(stdout.lines().last().unwrap()).unwrap();
    assert_eq!(
        seen,
        json!({"title": "Plumb check", "heading": "Hello from Plumb"})
    );
    within(endpoint.next_finished()).await.unwrap();

    let events = timeline.events();
    let webdriver: Vec<String> = events
        .iter()
        .filter(|e| e.stream == Stream::Action && e.body["source"] == "webdriver")
        .filter_map(|e| {
            Some(format!(
                "{} {}",
                e.body["method"].as_str()?,
                e.body["path"].as_str()?
            ))
        })
        .collect();
    assert_eq!(
        webdriver.first().map(String::as_str),
        Some("POST /session"),
        "{webdriver:?}"
    );
    assert!(
        webdriver.iter().any(|c| c.ends_with("/click")),
        "{webdriver:?}"
    );
    assert!(
        webdriver.last().unwrap().starts_with("DELETE /session/"),
        "{webdriver:?}"
    );
    // In BiDi mode WebdriverIO navigates over BiDi, not classic /url.
    let navigate = events
        .iter()
        .find(|e| e.stream == Stream::Action && e.body["command"] == "browsingContext.navigate")
        .unwrap_or_else(|| panic!("WebdriverIO's BiDi navigate was not recorded: {events:?}"));
    assert_eq!(navigate.body["source"], "bidi");
    assert!(
        events
            .iter()
            .any(|e| e.stream == Stream::Frame && e.cause == navigate.cause),
        "no frame after the navigation: {events:?}"
    );
    assert!(
        events
            .iter()
            .any(|e| e.stream == Stream::Network && e.body["url"] == url.as_str()),
        "{events:?}"
    );
    assert!(
        events
            .iter()
            .any(|e| e.stream == Stream::Log && e.body["text"] == "clicked"),
        "{events:?}"
    );
    assert!(
        events.iter().any(|e| e.stream == Stream::Frame),
        "{events:?}"
    );
}

#[tokio::test]
async fn status_answers_before_any_session() {
    let Some((endpoint, _)) = endpoint().await else {
        return;
    };
    let (status, body) = within(http(endpoint.local_addr(), "GET", "/status", None)).await;
    assert_eq!(status, 200);
    assert_eq!(body["value"]["ready"], true, "{body}");
}

#[tokio::test]
async fn an_unknown_session_is_an_invalid_session_id_error() {
    let Some((endpoint, _)) = endpoint().await else {
        return;
    };
    let (status, body) = within(http(
        endpoint.local_addr(),
        "GET",
        "/session/nope/title",
        None,
    ))
    .await;
    assert_eq!(status, 404);
    assert_eq!(body["value"]["error"], "invalid session id", "{body}");
}

#[tokio::test]
async fn a_web_page_cannot_start_a_session() {
    let Some((endpoint, timeline)) = endpoint().await else {
        return;
    };
    let new = json!({"capabilities": {"alwaysMatch": {"browserName": "chrome"}}});
    let (status, body) = within(http_with(
        endpoint.local_addr(),
        "POST",
        "/session",
        Some(new.clone()),
        &[("origin", "http://evil.example")],
    ))
    .await;
    assert_eq!(status, 403, "{body}");
    // A DNS rebinding page reaches Plumb under its own host name.
    let (status, body) = within(http_with(
        endpoint.local_addr(),
        "POST",
        "/session",
        Some(new),
        &[("host", "evil.example:4444")],
    ))
    .await;
    assert_eq!(status, 403, "{body}");
    assert!(timeline.events().is_empty());
}

#[tokio::test]
async fn a_path_that_is_not_webdriver_is_an_unknown_command() {
    let Some((endpoint, _)) = endpoint().await else {
        return;
    };
    let (status, body) = within(http(endpoint.local_addr(), "GET", "/nothing/here", None)).await;
    assert_eq!(status, 404);
    assert_eq!(body["value"]["error"], "unknown command", "{body}");
}

#[tokio::test]
async fn a_bidi_socket_for_an_unknown_session_is_refused_before_upgrading() {
    let Some((endpoint, _)) = endpoint().await else {
        return;
    };
    let url = format!("ws://{}/session/nope", endpoint.local_addr());
    let err = within(tokio_tungstenite::connect_async(url))
        .await
        .unwrap_err();
    match err {
        tokio_tungstenite::tungstenite::Error::Http(response) => {
            assert_eq!(response.status(), 404)
        }
        other => panic!("expected an HTTP 404, got {other:?}"),
    }
}

#[tokio::test]
async fn web_socket_url_in_first_match_still_makes_a_session() {
    let Some((endpoint, _)) = endpoint().await else {
        return;
    };
    let addr = endpoint.local_addr();
    let (status, body) = within(http(
        addr,
        "POST",
        "/session",
        Some(json!({"capabilities": {"firstMatch": [{"webSocketUrl": true}]}})),
    ))
    .await;
    assert_eq!(status, 200, "{body}");
    let ws = body["value"]["capabilities"]["webSocketUrl"]
        .as_str()
        .unwrap();
    assert!(ws.starts_with(&format!("ws://{addr}/session/")), "{ws}");
    let id = body["value"]["sessionId"].as_str().unwrap();
    let (status, _) = within(http(addr, "DELETE", &format!("/session/{id}"), None)).await;
    assert_eq!(status, 200);
    within(endpoint.next_finished()).await.unwrap();
}
