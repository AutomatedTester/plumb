//! Tape drift on a real browser: `drift::replay` sends each taped request
//! to the real source through the browser `PLUMB_BROWSER` names and
//! compares the shapes. Without that browser a test says so and passes,
//! unless `PLUMB_REQUIRE_BROWSER` is set, as it is in CI.

use std::{collections::BTreeMap, future::Future, sync::Arc, time::Duration};

use plumb_browser::browser::{Browser, LaunchOptions};
use plumb_protocol::world::{HeaderValue, Tape, TapeEntry, TapeRequest, TapeResponse};
use plumb_world::drift::{replay, Change};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    time::timeout,
};

async fn launch() -> Option<Arc<Browser>> {
    match LaunchOptions::try_from_env() {
        Ok(options) => Some(Arc::new(within(Browser::launch(&options)).await.unwrap())),
        Err(missing) => {
            assert!(
                std::env::var_os("PLUMB_REQUIRE_BROWSER").is_none(),
                "PLUMB_REQUIRE_BROWSER is set but {missing}"
            );
            eprintln!("skipped: {missing}");
            None
        }
    }
}

async fn within<T>(f: impl Future<Output = T>) -> T {
    timeout(Duration::from_secs(60), f)
        .await
        .expect("timed out")
}

/// Answers `GET /runs` with JSON and `POST /echo` with the body it was
/// sent, as JSON; gives the origin.
async fn serve() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                return;
            };
            tokio::spawn(async move {
                let mut buf = vec![0u8; 8192];
                let mut read = 0;
                let head_end = loop {
                    if let Some(i) = buf[..read].windows(4).position(|w| w == b"\r\n\r\n") {
                        break i + 4;
                    }
                    match socket.read(&mut buf[read..]).await {
                        Ok(0) | Err(_) => return,
                        Ok(n) => read += n,
                    }
                };
                let head = String::from_utf8_lossy(&buf[..head_end]).to_string();
                let length: usize = head
                    .lines()
                    .find_map(|l| {
                        let (k, v) = l.split_once(':')?;
                        k.eq_ignore_ascii_case("content-length")
                            .then(|| v.trim().parse().ok())?
                    })
                    .unwrap_or(0);
                while read < head_end + length {
                    match socket.read(&mut buf[read..]).await {
                        Ok(0) | Err(_) => break,
                        Ok(n) => read += n,
                    }
                }
                let body_in = String::from_utf8_lossy(&buf[head_end..read]).to_string();
                let path = head.split(' ').nth(1).unwrap_or("/");
                let content_type = head
                    .lines()
                    .find_map(|l| {
                        let (k, v) = l.split_once(':')?;
                        k.eq_ignore_ascii_case("content-type")
                            .then(|| v.trim().to_owned())
                    })
                    .unwrap_or_default();
                let body = match path {
                    "/runs" => r#"{"runs":[{"id":"r7","n":3}]}"#.to_owned(),
                    // Like a real API: JSON in, or 415.
                    "/json" if content_type != "application/json" => {
                        let reply = "HTTP/1.1 415 Unsupported Media Type\r\n\
                                     content-length: 0\r\nconnection: close\r\n\r\n";
                        let _ = socket.write_all(reply.as_bytes()).await;
                        return;
                    }
                    "/json" => format!(r#"{{"got":{body_in}}}"#),
                    "/echo" => format!(r#"{{"got":{body_in:?}}}"#),
                    _ => r#"{"error":"nope"}"#.to_owned(),
                };
                let status = if path == "/gone" {
                    "404 Not Found"
                } else {
                    "200 OK"
                };
                let reply = format!(
                    "HTTP/1.1 {status}\r\ncontent-type: application/json\r\n\
                     content-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = socket.write_all(reply.as_bytes()).await;
                let _ = socket.shutdown().await;
            });
        }
    });
    origin
}

fn entry(method: &str, url: String, body: Option<&str>, response: &str) -> TapeEntry {
    TapeEntry {
        request: TapeRequest {
            method: method.into(),
            url,
            headers: None,
            body: body.map(Into::into),
            encoding: None,
        },
        response: TapeResponse {
            status: 200,
            headers: Some(BTreeMap::from([(
                "content-type".into(),
                HeaderValue::One("application/json".into()),
            )])),
            body: Some(response.into()),
            encoding: None,
        },
    }
}

#[tokio::test]
async fn a_tape_whose_source_still_answers_the_same_shape_has_no_drift() {
    let Some(browser) = launch().await else {
        return;
    };
    let origin = serve().await;
    let tape = Tape {
        version: 1,
        test: "t".into(),
        recorded_at: "2026-12-20T15:00:00Z".into(),
        entries: vec![
            entry(
                "GET",
                format!("{origin}/runs"),
                None,
                r#"{"runs":[{"id":"r1","n":1}]}"#,
            ),
            entry(
                "POST",
                format!("{origin}/echo"),
                Some("hello"),
                r#"{"got":"before"}"#,
            ),
        ],
        provenance: None,
    };
    let drifted = within(replay(browser.clone(), browser.context(), &tape))
        .await
        .unwrap();
    assert_eq!(drifted, vec![]);
}

#[tokio::test]
async fn a_changed_shape_or_a_dead_source_is_drift() {
    let Some(browser) = launch().await else {
        return;
    };
    let origin = serve().await;
    let dead = {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        format!("http://{}", l.local_addr().unwrap())
    };
    let tape = Tape {
        version: 1,
        test: "t".into(),
        recorded_at: "2026-12-20T15:00:00Z".into(),
        entries: vec![
            entry(
                "GET",
                format!("{origin}/runs"),
                None,
                r#"{"runs":[{"id":1}],"total":1}"#,
            ),
            entry("GET", format!("{origin}/gone"), None, r#"{"error":"x"}"#),
            entry("GET", format!("{dead}/runs"), None, "{}"),
        ],
        provenance: None,
    };
    let drifted = within(replay(browser.clone(), browser.context(), &tape))
        .await
        .unwrap();
    let changes: Vec<_> = drifted
        .iter()
        .map(|d| (d.entry, d.changes.clone()))
        .collect();
    assert_eq!(changes.len(), 3, "{drifted:?}");
    assert_eq!(
        changes[0],
        (
            0,
            vec![
                Change::Type {
                    path: "$.runs[].id".into(),
                    taped: "number".into(),
                    live: "string".into()
                },
                Change::Added {
                    path: "$.runs[].n".into()
                },
                Change::Removed {
                    path: "$.total".into()
                },
            ]
        )
    );
    assert_eq!(
        changes[1],
        (
            1,
            vec![Change::Status {
                taped: 200,
                live: 404
            }]
        )
    );
    assert_eq!(changes[2].0, 2);
    assert!(
        matches!(changes[2].1.as_slice(), [Change::Unreachable(_)]),
        "{:?}",
        changes[2]
    );
}

#[tokio::test]
async fn taped_request_headers_and_url_forms_are_replayed() {
    let Some(browser) = launch().await else {
        return;
    };
    let origin = serve().await;
    let mut json_post = entry(
        "POST",
        format!("{origin}/json"),
        Some(r#"{"a":1}"#),
        r#"{"got":{"a":0}}"#,
    );
    json_post.request.headers = Some(BTreeMap::from([(
        "content-type".into(),
        HeaderValue::One("application/json".into()),
    )]));
    // As a person might write it: the browser's form has no explicit
    // default port and a lower-case host.
    let port = origin.rsplit(':').next().unwrap().to_owned();
    let odd = entry(
        "GET",
        format!("HTTP://LOCALHOST:{port}/runs#top"),
        None,
        r#"{"runs":[]}"#,
    );
    let tape = Tape {
        version: 1,
        test: "t".into(),
        recorded_at: "2026-12-20T15:00:00Z".into(),
        entries: vec![json_post, odd],
        provenance: None,
    };
    let drifted = within(replay(browser.clone(), browser.context(), &tape))
        .await
        .unwrap();
    assert_eq!(drifted, vec![]);
}
