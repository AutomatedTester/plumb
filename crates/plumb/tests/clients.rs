//! `plumb up` and the thin clients: build, test, ci and query. Each client
//! test points the binary at a daemon running a fake engine in this process,
//! so it checks what the CLI sends and how it reports what comes back.

use std::{
    io::{BufRead, BufReader},
    net::SocketAddr,
    process::{Command, Output, Stdio},
    sync::{Arc, Mutex},
};

use async_trait::async_trait;
use futures_util::{SinkExt, StreamExt};
use plumb_daemon::{
    engine::{Engine, EngineResult},
    Daemon,
};
use plumb_protocol::{
    protocol::{
        BuildRunParams, Error, ErrorKind, ItemOutcome, RunItem, TestRunParams, TimelineQueryParams,
    },
    timeline::{Event, Stream},
};
use serde_json::{json, Value};
use tokio_tungstenite::tungstenite::Message;

fn plumb() -> Command {
    Command::new(env!("CARGO_BIN_EXE_plumb"))
}

fn item(name: &str, outcome: ItemOutcome, reason: Option<&str>) -> RunItem {
    RunItem {
        name: name.into(),
        outcome,
        reason: reason.map(Into::into),
    }
}

#[derive(Default)]
struct Fake {
    build_items: Vec<RunItem>,
    test_items: Vec<RunItem>,
    /// Every call the engine saw, in order, as `method params`.
    calls: Mutex<Vec<String>>,
}

/// Lets a test keep a handle on the fake after the daemon owns it.
struct Shared(Arc<Fake>);

impl std::ops::Deref for Shared {
    type Target = Fake;
    fn deref(&self) -> &Fake {
        &self.0
    }
}

#[async_trait]
impl Engine for Shared {
    async fn build(&self, _run: &str, p: BuildRunParams) -> EngineResult<Vec<RunItem>> {
        self.calls
            .lock()
            .unwrap()
            .push(format!("build.run {}", serde_json::to_string(&p).unwrap()));
        Ok(self.build_items.clone())
    }
    async fn test(&self, _run: &str, p: TestRunParams) -> EngineResult<Vec<RunItem>> {
        self.calls
            .lock()
            .unwrap()
            .push(format!("test.run {}", serde_json::to_string(&p).unwrap()));
        Ok(self.test_items.clone())
    }
    async fn events(&self, q: &TimelineQueryParams) -> EngineResult<Vec<Event>> {
        if q.run != "r1" {
            return Err(Error::new(
                ErrorKind::NotFound,
                format!("no run {:?}", q.run),
            ));
        }
        let from = q.from_seq.unwrap_or(0);
        let to = q.to_seq.unwrap_or(4).min(4);
        Ok((from..=to)
            .map(|seq| Event {
                seq,
                t: seq,
                stream: Stream::Log,
                run: "r1".into(),
                cause: None,
                body: json!({"text": format!("event number {seq}")}),
            })
            .collect())
    }
}

/// Starts a daemon with `fake` on its own runtime and returns its URL.
fn daemon(fake: Arc<Fake>) -> String {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async move {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            tx.send(listener.local_addr().unwrap()).unwrap();
            plumb_daemon::serve(listener, Arc::new(Daemon::new(Shared(fake))))
                .await
                .unwrap();
        });
    });
    let addr: SocketAddr = rx.recv().unwrap();
    format!("ws://{addr}")
}

fn run(args: &[&str]) -> (i32, String, String) {
    let Output {
        status,
        stdout,
        stderr,
    } = plumb().args(args).output().unwrap();
    (
        status.code().expect("exited normally"),
        String::from_utf8(stdout).unwrap(),
        String::from_utf8(stderr).unwrap(),
    )
}

// ---------------------------------------------------------------- plumb up

#[tokio::test]
async fn up_reports_its_address_and_answers_the_protocol() {
    let mut child = KillOnDrop(
        plumb()
            .args(["up", "--listen", "127.0.0.1:0"])
            .stdout(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let mut line = String::new();
    BufReader::new(child.0.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    let url = line
        .trim()
        .strip_prefix("plumb daemon listening on ")
        .unwrap_or_else(|| panic!("got {line:?}"))
        .to_string();

    let (mut socket, _) = tokio_tungstenite::connect_async(&url).await.unwrap();
    let request = json!({"jsonrpc": "2.0", "id": 1, "method": "session.new", "params": {}});
    socket
        .send(Message::Text(request.to_string().into()))
        .await
        .unwrap();
    let reply = loop {
        if let Message::Text(t) = socket.next().await.unwrap().unwrap() {
            break serde_json::from_str::<Value>(&t).unwrap();
        }
    };
    drop(child);
    assert!(reply["result"]["session"].is_string(), "{reply}");
}

/// Stops a child process even when the test fails first.
struct KillOnDrop(std::process::Child);

impl Drop for KillOnDrop {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

// ---------------------------------------------------------------- test

#[test]
fn a_passing_test_run_exits_zero_and_lists_every_item() {
    let url = daemon(Arc::new(Fake {
        test_items: vec![
            item("unit::adds", ItemOutcome::Pass, None),
            item(
                "unit::slow",
                ItemOutcome::Skipped,
                Some("unchanged since r-0"),
            ),
        ],
        ..Fake::default()
    }));
    let (code, out, _) = run(&["test", "--daemon", &url]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("pass") && out.contains("unit::adds"), "{out}");
    assert!(
        out.contains("skipped") && out.contains("unchanged since r-0"),
        "{out}"
    );
    let last = out.lines().last().unwrap();
    assert!(
        last.contains("pass") && last.contains("1 passed") && last.contains("1 skipped"),
        "{last}"
    );
}

#[test]
fn a_failing_test_exits_one_and_says_why() {
    let url = daemon(Arc::new(Fake {
        test_items: vec![
            item("unit::adds", ItemOutcome::Pass, None),
            item("e2e::pay", ItemOutcome::Fail, Some("Pay stayed disabled")),
        ],
        ..Fake::default()
    }));
    let (code, out, _) = run(&["test", "--daemon", &url]);
    assert_eq!(code, 1, "{out}");
    assert!(
        out.contains("e2e::pay") && out.contains("Pay stayed disabled"),
        "{out}"
    );
}

#[test]
fn a_tool_error_is_neither_pass_nor_fail() {
    let url = daemon(Arc::new(Fake {
        test_items: vec![item(
            "e2e::pay",
            ItemOutcome::ToolError,
            Some("browser crashed"),
        )],
        ..Fake::default()
    }));
    let (code, out, _) = run(&["test", "--daemon", &url]);
    assert_eq!(code, 3, "{out}");
    assert!(out.lines().last().unwrap().contains("tool_error"), "{out}");
}

#[test]
fn test_passes_selection_and_filter_through() {
    let fake = passing();
    let url = daemon(fake.clone());
    let (code, _, err) = run(&["test", "--affected", "--filter", "e2e::", "--daemon", &url]);
    assert_eq!(code, 0, "{err}");
    assert_eq!(
        *fake.calls.lock().unwrap(),
        vec![r#"test.run {"selection":"affected","filter":"e2e::"}"#.to_string()]
    );
}

// ---------------------------------------------------------------- build and ci

#[test]
fn build_passes_targets_through() {
    let fake = passing();
    let url = daemon(fake.clone());
    let (code, _, err) = run(&[
        "build",
        "cargo:plumb",
        "npm:@plumb/client",
        "--daemon",
        &url,
    ]);
    assert_eq!(code, 0, "{err}");
    assert_eq!(
        *fake.calls.lock().unwrap(),
        vec![r#"build.run {"targets":["cargo:plumb","npm:@plumb/client"]}"#.to_string()]
    );
}

#[test]
fn ci_builds_everything_then_tests_everything() {
    let fake = Arc::new(Fake {
        build_items: vec![item("cargo:plumb", ItemOutcome::Pass, None)],
        test_items: vec![item("unit::adds", ItemOutcome::Pass, None)],
        ..Fake::default()
    });
    let url = daemon(fake.clone());
    let (code, out, err) = run(&["ci", "--daemon", &url]);
    assert_eq!(code, 0, "{out}{err}");
    assert_eq!(
        *fake.calls.lock().unwrap(),
        vec![
            "build.run {}".to_string(),
            r#"test.run {"selection":"all"}"#.to_string()
        ]
    );
    assert!(
        out.contains("cargo:plumb") && out.contains("unit::adds"),
        "{out}"
    );
}

#[test]
fn ci_does_not_test_a_broken_build() {
    let fake = Arc::new(Fake {
        build_items: vec![item("cargo:plumb", ItemOutcome::Fail, Some("error[E0308]"))],
        test_items: vec![item("unit::adds", ItemOutcome::Pass, None)],
        ..Fake::default()
    });
    let url = daemon(fake.clone());
    let (code, out, _) = run(&["ci", "--daemon", &url]);
    assert_eq!(code, 1, "{out}");
    assert_eq!(fake.calls.lock().unwrap().len(), 1);
}

#[test]
fn ci_does_not_test_when_the_build_could_not_tell() {
    let fake = Arc::new(Fake {
        build_items: vec![item(
            "cargo:plumb",
            ItemOutcome::ToolError,
            Some("cargo crashed"),
        )],
        test_items: vec![item("unit::adds", ItemOutcome::Pass, None)],
        ..Fake::default()
    });
    let url = daemon(fake.clone());
    let (code, out, _) = run(&["ci", "--daemon", &url]);
    assert_eq!(code, 3, "{out}");
    assert_eq!(fake.calls.lock().unwrap().len(), 1);
}

// ---------------------------------------------------------------- query

#[test]
fn query_passes_the_sequence_range_through() {
    let url = daemon(Arc::new(Fake::default()));
    let (code, out, err) = run(&["query", "r1", "--from", "2", "--to", "3", "--daemon", &url]);
    assert_eq!(code, 0, "{err}");
    let seqs: Vec<u64> = out
        .lines()
        .map(|l| {
            serde_json::from_str::<Value>(l).unwrap()["seq"]
                .as_u64()
                .unwrap()
        })
        .collect();
    assert_eq!(seqs, vec![2, 3]);
}

#[test]
fn query_prints_every_event_as_a_json_line_across_pages() {
    let url = daemon(Arc::new(Fake::default()));
    let (code, out, err) = run(&["query", "r1", "--max-bytes", "120", "--daemon", &url]);
    assert_eq!(code, 0, "{err}");
    let seqs: Vec<u64> = out
        .lines()
        .map(|l| {
            serde_json::from_str::<Value>(l).unwrap()["seq"]
                .as_u64()
                .unwrap()
        })
        .collect();
    assert_eq!(seqs, vec![0, 1, 2, 3, 4]);
}

#[test]
fn query_for_an_unknown_run_is_a_usage_error() {
    let url = daemon(Arc::new(Fake::default()));
    let (code, _, err) = run(&["query", "nope", "--daemon", &url]);
    assert_eq!(code, 2, "{err}");
    assert!(err.contains("no run \"nope\""), "{err}");
}

// ---------------------------------------------------------------- the daemon itself

#[test]
fn without_daemon_the_cli_runs_one_in_process() {
    // Nothing is wired into the built-in engine yet, so this is an honest
    // not_implemented tool error rather than a pass.
    let (code, _, err) = run(&["test"]);
    assert_eq!(code, 3, "{err}");
    assert!(err.contains("not implemented"), "{err}");
}

#[test]
fn a_daemon_that_is_not_a_websocket_url_is_a_usage_error() {
    let (code, _, err) = run(&["test", "--daemon", "localhost:7777"]);
    assert_eq!(code, 2, "{err}");
    assert!(err.contains("ws://"), "{err}");
}

#[test]
fn an_unreachable_daemon_is_a_tool_error() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    drop(listener);
    let (code, _, err) = run(&["test", "--daemon", &format!("ws://{addr}")]);
    assert_eq!(code, 3, "{err}");
    assert!(err.contains("cannot reach"), "{err}");
}

/// A fake whose build and test each report one passing item.
fn passing() -> Arc<Fake> {
    Arc::new(Fake {
        build_items: vec![item("cargo:plumb", ItemOutcome::Pass, None)],
        test_items: vec![item("unit::adds", ItemOutcome::Pass, None)],
        ..Fake::default()
    })
}
