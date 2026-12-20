//! The live view, served over HTTP from a timelines directory in the layout
//! the live view reads (see testdata/timelines/README.md): `index.json`,
//! `<run>/run.json`, `<run>/events.jsonl` and `blobs/<hex>`.

use plumb_engine::view;
use plumb_protocol::timeline::{RunOutcome, Stream};
use plumb_timeline::{RunOptions, Store, TimelineWriter};
use serde_json::{json, Value};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};

struct Served {
    addr: std::net::SocketAddr,
    store: Store,
    _dir: tempfile::TempDir,
}

async fn served() -> Served {
    let dir = tempfile::tempdir().unwrap();
    let timelines = dir.path().join("timelines");
    let assets = dir.path().join("assets");
    std::fs::create_dir_all(&assets).unwrap();
    std::fs::write(
        assets.join("index.html"),
        "<!doctype html><script src=\"./app.js\"></script>",
    )
    .unwrap();
    std::fs::write(assets.join("app.js"), "console.log('app')").unwrap();
    let store = Store::open(&timelines).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(view::serve(listener, timelines, assets));
    Served {
        addr,
        store,
        _dir: dir,
    }
}

/// Sends one GET and returns the status, the headers (lower-cased) and the
/// body.
async fn get_with_host(s: &Served, path: &str, host: &str) -> (u16, String, Vec<u8>) {
    let mut tcp = TcpStream::connect(s.addr).await.unwrap();
    let request = format!("GET {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n");
    tcp.write_all(request.as_bytes()).await.unwrap();
    let mut reply = Vec::new();
    tcp.read_to_end(&mut reply).await.unwrap();
    let split = reply
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .expect("a header block");
    let head = String::from_utf8(reply[..split].to_vec())
        .unwrap()
        .to_lowercase();
    let status = head[9..12].parse().unwrap();
    (status, head, reply[split + 4..].to_vec())
}

async fn get(s: &Served, path: &str) -> (u16, String, Vec<u8>) {
    get_with_host(s, path, &s.addr.to_string()).await
}

fn json_of(body: &[u8]) -> Value {
    serde_json::from_slice(body).unwrap()
}

fn record(store: &Store, id: &str, started_at: &str, outcome: RunOutcome) {
    let w = store
        .create_run(
            id,
            RunOptions {
                started_at: started_at.into(),
                ..RunOptions::default()
            },
        )
        .unwrap();
    w.append(
        Stream::Log,
        None,
        json!({"level": "info", "source": "test", "text": id}),
    )
    .unwrap();
    w.finish(outcome).unwrap();
}

#[tokio::test]
async fn the_page_and_its_scripts_are_served() {
    let s = served().await;
    let (status, head, body) = get(&s, "/").await;
    assert_eq!(status, 200);
    assert!(head.contains("content-type: text/html"), "{head}");
    assert!(head.contains("content-security-policy"), "{head}");
    assert!(String::from_utf8_lossy(&body).contains("app.js"));
    let (status, head, _) = get(&s, "/app.js").await;
    assert_eq!(status, 200);
    assert!(head.contains("content-type: text/javascript"), "{head}");
}

#[tokio::test]
async fn the_run_list_is_newest_first_and_each_run_reads_back() {
    let s = served().await;
    record(&s.store, "r-old", "2026-12-20T09:00:00Z", RunOutcome::Pass);
    record(&s.store, "r-new", "2026-12-20T10:00:00Z", RunOutcome::Fail);
    let (status, _, body) = get(&s, "/timelines/index.json").await;
    assert_eq!(status, 200);
    assert_eq!(json_of(&body), json!({"runs": ["r-new", "r-old"]}));

    let (_, _, body) = get(&s, "/timelines/r-new/run.json").await;
    assert_eq!(json_of(&body)["outcome"], "fail");
    let (_, head, body) = get(&s, "/timelines/r-new/events.jsonl").await;
    assert!(head.contains("no-store"), "{head}");
    let first: Value = serde_json::from_slice(body.split(|b| *b == b'\n').next().unwrap()).unwrap();
    assert_eq!(first["body"]["text"], "r-new");
}

#[tokio::test]
async fn a_run_still_going_is_listed_as_it_is_written() {
    let s = served().await;
    let w = s
        .store
        .create_run(
            "r-live",
            RunOptions {
                started_at: "2026-12-20T10:00:00Z".into(),
                ..RunOptions::default()
            },
        )
        .unwrap();
    let (_, _, body) = get(&s, "/timelines/r-live/run.json").await;
    assert_eq!(json_of(&body)["outcome"], "running");
    w.append(Stream::Log, None, json!({"text": "later"}))
        .unwrap();
    let (_, _, body) = get(&s, "/timelines/r-live/events.jsonl").await;
    assert!(String::from_utf8_lossy(&body).contains("later"));
    w.finish(RunOutcome::Pass).unwrap();
}

#[tokio::test]
async fn blobs_are_served_as_inert_content() {
    let s = served().await;
    let png = [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 1, 2, 3];
    let w = s
        .store
        .create_run(
            "r-frame",
            RunOptions {
                started_at: "2026-12-20T10:00:00Z".into(),
                ..RunOptions::default()
            },
        )
        .unwrap();
    let hash = w.put_blob(&png).unwrap();
    w.finish(RunOutcome::Pass).unwrap();
    let hex = hash.0.strip_prefix("sha256:").unwrap();
    let (status, head, body) = get(&s, &format!("/timelines/blobs/{hex}")).await;
    assert_eq!(status, 200);
    assert_eq!(body, png);
    assert!(head.contains("content-type: image/png"), "{head}");
    assert!(head.contains("sandbox"), "{head}");
}

#[tokio::test]
async fn nothing_outside_the_timelines_and_assets_is_served() {
    let s = served().await;
    for path in [
        "/timelines/../../etc/passwd",
        "/timelines/%2e%2e/assets/app.js",
        "/timelines/r-none/run.json",
        "/timelines/blobs/not-hex",
        "/elsewhere.txt",
        "/sub/app.js",
    ] {
        let (status, _, _) = get(&s, path).await;
        assert_eq!(status, 404, "{path}");
    }
}

#[tokio::test]
async fn only_local_host_names_are_answered() {
    // A web page cannot read recorded timelines through DNS rebinding.
    let s = served().await;
    let (status, _, _) = get_with_host(&s, "/", &format!("evil.example:{}", s.addr.port())).await;
    assert_eq!(status, 421);
    let (status, _, _) = get_with_host(&s, "/", &format!("localhost:{}", s.addr.port())).await;
    assert_eq!(status, 200);
}

#[tokio::test]
async fn without_a_built_live_view_the_page_says_how_to_build_it() {
    let dir = tempfile::tempdir().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(view::serve(
        listener,
        dir.path().join("t"),
        dir.path().join("missing"),
    ));
    let s = Served {
        addr,
        store: Store::open(dir.path().join("t")).unwrap(),
        _dir: dir,
    };
    let (status, _, body) = get(&s, "/").await;
    assert_eq!(status, 503);
    assert!(String::from_utf8_lossy(&body).contains("npm run build -w liveview"));
}
