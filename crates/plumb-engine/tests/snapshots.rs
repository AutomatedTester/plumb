//! Snapshots through the wired engine: `snapshot.save` keeps a session's
//! browser state under its key's id, and `snapshot.restore` puts it into
//! another session's user context before the app opens, recording that on
//! the run. Real Chrome or Firefox, over WebDriver BiDi only, through
//! Plumb's own driver.
//!
//! These need a browser (`PLUMB_BROWSER` and its variables). Without one a
//! test says so and passes, unless `PLUMB_REQUIRE_BROWSER` is set, as in CI.

use std::{path::Path, time::Duration};

use plumb_browser::browser::LaunchOptions;
use plumb_build::driver::Driver;
use plumb_daemon::{Daemon, Dispatch};
use plumb_engine::Wired;
use plumb_protocol::{
    protocol::{ErrorKind, Method, SnapshotKey},
    timeline::RunOutcome,
};
use serde_json::{json, Value};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};

/// The app: `?setup` stores a theme and a cookie; every load says what is
/// stored.
const PAGE: &str = r#"<!doctype html><title>app</title><script>
if (location.search === '?setup') {
  localStorage.setItem('theme', 'dark');
  document.cookie = 'sid=abc; max-age=3600; path=/';
}
addEventListener('DOMContentLoaded', () => {
  for (const text of ['Theme ' + localStorage.getItem('theme'), 'Cookie ' + document.cookie]) {
    const p = document.createElement('p');
    p.textContent = text;
    document.body.append(p);
  }
});
</script>"#;

/// A page that only shows what it stores once a slow request answers, so
/// it settles well after it is interactive.
const SLOW_PAGE: &str = r#"<!doctype html><title>slow</title><script>
addEventListener('DOMContentLoaded', async () => {
  await fetch('/slow-data');
  const p = document.createElement('p');
  p.textContent = 'Theme ' + localStorage.getItem('theme');
  document.body.append(p);
});
</script>"#;

/// Serves [`SLOW_PAGE`] at `/slow`, an empty answer half a second late at
/// `/slow-data`, and [`PAGE`] at every other path; returns the port.
async fn serve() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                return;
            };
            tokio::spawn(async move {
                let mut buf = vec![0u8; 8192];
                let mut read = 0;
                while !buf[..read].windows(4).any(|w| w == b"\r\n\r\n") {
                    match socket.read(&mut buf[read..]).await {
                        Ok(0) | Err(_) => return,
                        Ok(n) => read += n,
                    }
                }
                let head = String::from_utf8_lossy(&buf[..read]);
                let path = head.split(' ').nth(1).unwrap_or("/").to_owned();
                let body = match path.as_str() {
                    "/slow" => SLOW_PAGE,
                    "/slow-data" => {
                        tokio::time::sleep(Duration::from_millis(500)).await;
                        ""
                    }
                    _ => PAGE,
                };
                let reply = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: text/html\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = socket.write_all(reply.as_bytes()).await;
            });
        }
    });
    port
}

fn browser() -> Option<LaunchOptions> {
    let options = LaunchOptions::from_env();
    if options.is_none() {
        assert!(
            std::env::var_os("PLUMB_REQUIRE_BROWSER").is_none(),
            "PLUMB_REQUIRE_BROWSER is set but no browser was found"
        );
        eprintln!("skipped: no browser (set PLUMB_BROWSER and its variables)");
    }
    options
}

struct Client {
    daemon: Daemon,
}

impl Client {
    /// An engine over the repository at `dir`, keeping timelines there.
    fn new(dir: &Path, options: LaunchOptions) -> Client {
        let engine = Wired::new(Driver::new(dir), dir.join("timelines"))
            .unwrap()
            .with_browser(Some(options));
        Client {
            daemon: Daemon::new(engine),
        }
    }

    /// The same, recording each test's tape.
    fn recording(dir: &Path, options: LaunchOptions) -> Client {
        let engine = Wired::new(Driver::new(dir), dir.join("timelines"))
            .unwrap()
            .with_browser(Some(options))
            .recording_tapes();
        Client {
            daemon: Daemon::new(engine),
        }
    }

    async fn call(
        &self,
        method: Method,
        params: Value,
    ) -> Result<Value, plumb_protocol::protocol::Error> {
        tokio::time::timeout(Duration::from_secs(60), self.daemon.call(method, params))
            .await
            .expect("timed out")
    }

    async fn ok(&self, method: Method, params: Value) -> Value {
        self.call(method, params.clone())
            .await
            .unwrap_or_else(|e| panic!("{} {params}: {e:?}", method.as_str()))
    }

    /// A new session: its id and its run.
    async fn session(&self) -> (String, String) {
        let new = self.ok(Method::SessionNew, json!({})).await;
        (
            new["session"].as_str().unwrap().to_owned(),
            new["run"].as_str().unwrap().to_owned(),
        )
    }

    async fn open(&self, session: &str, url: &str) {
        self.ok(Method::AppOpen, json!({"session": session, "url": url}))
            .await;
    }

    /// What the page says is stored.
    async fn stored(&self, session: &str) -> Vec<String> {
        let tree = self.ok(Method::TreeGet, json!({"session": session})).await;
        let mut out = Vec::new();
        collect(&tree, &mut out);
        out
    }

    async fn end(&self, session: &str) {
        self.ok(Method::SessionEnd, json!({"session": session}))
            .await;
    }

    async fn events(&self, run: &str) -> Vec<Value> {
        let events = self.ok(Method::TimelineQuery, json!({"run": run})).await;
        events["events"].as_array().unwrap().clone()
    }
}

fn collect(node: &Value, out: &mut Vec<String>) {
    match node {
        Value::Object(map) => {
            if let Some(Value::String(name)) = map.get("name") {
                let said = name.starts_with("Theme ") || name.starts_with("Cookie ");
                if said && !out.contains(name) {
                    out.push(name.clone());
                }
            }
            map.values().for_each(|v| collect(v, out));
        }
        Value::Array(items) => items.iter().for_each(|v| collect(v, out)),
        _ => {}
    }
}

fn key() -> SnapshotKey {
    SnapshotKey {
        name: "dark-theme".into(),
        setup: "e2e/snapshots/theme.ts#dark".into(),
        inputs: format!("sha256:{}", "ab".repeat(32)),
    }
}

/// Saves the state `?setup` leaves as [`key`]'s snapshot.
async fn save(c: &Client, port: u16) -> Value {
    let (s, _) = c.session().await;
    c.open(&s, &format!("http://127.0.0.1:{port}/?setup")).await;
    let k = key();
    let info = c
        .ok(
            Method::SnapshotSave,
            json!({"session": s, "name": k.name, "setup": k.setup, "inputs": k.inputs}),
        )
        .await;
    c.end(&s).await;
    info
}

#[tokio::test]
async fn a_saved_snapshot_is_restored_before_the_app_opens_and_recorded() {
    let Some(options) = browser() else { return };
    let dir = tempfile::tempdir().unwrap();
    let c = Client::new(dir.path(), options);
    let port = serve().await;

    let saved = save(&c, port).await;
    assert_eq!(saved["id"], key().id(), "{saved}");
    assert_eq!(saved["name"], "dark-theme", "{saved}");
    assert!(saved["bytes"].as_u64().unwrap() > 0, "{saved}");

    let (s, run) = c.session().await;
    let restored = c
        .ok(
            Method::SnapshotRestore,
            json!({"session": s, "id": key().id()}),
        )
        .await;
    assert_eq!(restored, saved);
    c.open(&s, &format!("http://127.0.0.1:{port}/")).await;
    assert_eq!(c.stored(&s).await, ["Theme dark", "Cookie sid=abc"]);
    c.end(&s).await;

    let events = c.events(&run).await;
    let at = events
        .iter()
        .position(|e| e["body"]["event"] == "snapshot.restored")
        .unwrap_or_else(|| panic!("no snapshot.restored in {events:#?}"));
    assert_eq!(
        events[at]["body"],
        json!({
            "source": "plumb", "event": "snapshot.restored", "name": "dark-theme",
            "id": key().id(), "state": saved["blob"], "bytes": saved["bytes"],
        })
    );
    assert_eq!(events[at]["stream"], "action");
    // Before the app opened: the first tree comes after it.
    let tree = events.iter().position(|e| e["stream"] == "tree").unwrap();
    assert!(at < tree, "{events:#?}");
    // The restore's own pages are not the app's.
    assert!(
        !events
            .iter()
            .any(|e| e.to_string().contains("__plumb_restore__")),
        "{events:#?}"
    );
}

#[tokio::test]
async fn a_snapshot_outlives_the_engine_that_saved_it() {
    let Some(options) = browser() else { return };
    let dir = tempfile::tempdir().unwrap();
    let port = serve().await;
    let saved = save(&Client::new(dir.path(), options.clone()), port).await;

    let c = Client::new(dir.path(), options);
    let (s, _) = c.session().await;
    let restored = c
        .ok(
            Method::SnapshotRestore,
            json!({"session": s, "id": key().id()}),
        )
        .await;
    assert_eq!(restored, saved);
    c.open(&s, &format!("http://127.0.0.1:{port}/")).await;
    assert_eq!(c.stored(&s).await, ["Theme dark", "Cookie sid=abc"]);
    c.end(&s).await;
}

/// A snapshot built while recording tapes saw the live network, and one
/// built in replay saw the tapes, so neither is restored in the other mode.
#[tokio::test]
async fn a_snapshot_saved_while_recording_tapes_is_not_restored_in_replay() {
    let Some(options) = browser() else { return };
    let dir = tempfile::tempdir().unwrap();
    let port = serve().await;
    let recording = Client::recording(dir.path(), options.clone());
    let saved = save(&recording, port).await;

    let replaying = Client::new(dir.path(), options);
    let (s, _) = replaying.session().await;
    let restore = json!({"session": s, "id": key().id()});
    let err = replaying
        .call(Method::SnapshotRestore, restore)
        .await
        .unwrap_err();
    assert_eq!(err.data.kind, ErrorKind::NotFound, "{err:?}");
    replaying.end(&s).await;

    // Replay saves its own, and recording still restores the one it saved.
    let replayed = save(&replaying, port).await;
    assert_eq!(replayed["id"], saved["id"]);
    let (s, _) = recording.session().await;
    let restored = recording
        .ok(
            Method::SnapshotRestore,
            json!({"session": s, "id": key().id()}),
        )
        .await;
    assert_eq!(restored, saved);
    recording.end(&s).await;

    // A recording's snapshot lasts only as long as the engine that saved
    // it: the next recording sees the live network afresh. An engine that
    // opens no session, as for a query, records nothing and forgets nothing.
    let next = Client::recording(dir.path(), browser().unwrap());
    let recordings = dir.path().join("timelines/snapshots/recording");
    assert!(recordings.exists(), "{}", recordings.display());
    let (s, _) = next.session().await;
    let err = next
        .call(
            Method::SnapshotRestore,
            json!({"session": s, "id": key().id()}),
        )
        .await
        .unwrap_err();
    assert_eq!(err.data.kind, ErrorKind::NotFound, "{err:?}");
    next.end(&s).await;
}

/// The session that builds a test's snapshot records its own tape, named
/// for the snapshot, so the test's tape holds only the test's requests.
#[tokio::test]
async fn the_session_that_builds_a_snapshot_records_the_snapshots_tape() {
    let Some(options) = browser() else { return };
    let dir = themed_repo();
    std::fs::write(
        dir.path().join("package.json"),
        r#"{"name":"root","private":true,"workspaces":["e2e"]}"#,
    )
    .unwrap();
    std::fs::create_dir_all(dir.path().join("e2e")).unwrap();
    std::fs::write(
        dir.path().join("e2e/package.json"),
        r#"{"name":"@plumb/e2e"}"#,
    )
    .unwrap();
    let c = Client::recording(dir.path(), options);
    let port = serve().await;

    let first = c
        .ok(
            Method::SessionNew,
            json!({"test": "@plumb/e2e::themed page shows the theme"}),
        )
        .await;
    assert_eq!(first["snapshot"]["restored"], false, "{first}");
    let s = first["session"].as_str().unwrap();
    c.open(s, &format!("http://127.0.0.1:{port}/?setup")).await;
    let k = &first["snapshot"];
    c.ok(
        Method::SnapshotSave,
        json!({"session": s, "name": k["name"], "setup": k["setup"], "inputs": k["inputs"]}),
    )
    .await;
    c.end(s).await;

    let tapes = dir.path().join("e2e/tapes");
    // Its world passes the app's server through, so the tape is empty.
    assert!(tapes.join("snapshot-dark-theme.json").exists());
    assert!(!tapes.join("themed-page-shows-the-theme.json").exists());
}

#[tokio::test]
async fn an_unsaved_snapshot_is_not_found_and_says_to_save_it() {
    let Some(options) = browser() else { return };
    let dir = tempfile::tempdir().unwrap();
    let c = Client::new(dir.path(), options);
    let (s, run) = c.session().await;
    let err = c
        .call(
            Method::SnapshotRestore,
            json!({"session": s, "id": key().id()}),
        )
        .await
        .unwrap_err();
    assert_eq!(err.data.kind, ErrorKind::NotFound, "{err:?}");
    assert_eq!(err.data.next[0].method, Method::SnapshotSave, "{err:?}");
    c.end(&s).await;
    // Nothing was wrong with the app.
    let record = plumb_timeline::Store::open(dir.path().join("timelines"))
        .unwrap()
        .run_info(&run)
        .unwrap();
    assert_eq!(record.outcome, RunOutcome::Pass);
}

#[tokio::test]
async fn a_snapshot_cannot_be_restored_once_the_app_is_open() {
    let Some(options) = browser() else { return };
    let dir = tempfile::tempdir().unwrap();
    let c = Client::new(dir.path(), options);
    let port = serve().await;
    save(&c, port).await;
    let (s, _) = c.session().await;
    c.open(&s, &format!("http://127.0.0.1:{port}/")).await;
    let err = c
        .call(
            Method::SnapshotRestore,
            json!({"session": s, "id": key().id()}),
        )
        .await
        .unwrap_err();
    assert_eq!(err.data.kind, ErrorKind::InvalidParams, "{err:?}");
    c.end(&s).await;
}

#[tokio::test]
async fn after_a_restore_opening_the_app_waits_until_it_settles() {
    let Some(options) = browser() else { return };
    let dir = tempfile::tempdir().unwrap();
    let c = Client::new(dir.path(), options);
    let port = serve().await;
    save(&c, port).await;
    let (s, _) = c.session().await;
    c.ok(
        Method::SnapshotRestore,
        json!({"session": s, "id": key().id()}),
    )
    .await;
    // The restore's own pages must not settle the app's.
    c.open(&s, &format!("http://127.0.0.1:{port}/slow")).await;
    assert_eq!(c.stored(&s).await, ["Theme dark"]);
    c.end(&s).await;
}

#[tokio::test]
async fn pruning_keeps_a_saved_snapshot() {
    let Some(options) = browser() else { return };
    let dir = tempfile::tempdir().unwrap();
    let port = serve().await;
    let saved = save(&Client::new(dir.path(), options.clone()), port).await;
    // Prune everything older than now: every run's passes are superseded
    // or kept, but no run names the snapshot's state.
    let engine = Wired::new(Driver::new(dir.path()), dir.path().join("timelines")).unwrap();
    engine.prune(Duration::ZERO).unwrap();
    let blob = plumb_timeline::Hash(saved["blob"].as_str().unwrap().to_owned());
    let store = plumb_timeline::Store::open(dir.path().join("timelines")).unwrap();
    assert!(store.blobs().contains(&blob).unwrap(), "{saved}");
}

/// A repository whose `[world]` starts the tests named `themed *` from the
/// `dark-theme` snapshot, built by `snap/theme.ts#dark`.
fn themed_repo() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("snap")).unwrap();
    std::fs::write(
        dir.path().join("snap/theme.ts"),
        "export function dark() {}\n",
    )
    .unwrap();
    std::fs::write(
        dir.path().join("plumb.toml"),
        r#"
[world]
clock = { mode = "real" }
pass_through = ["127.0.0.1:*"]

[world.snapshots.dark-theme]
setup = "snap/theme.ts#dark"

[[world.overrides]]
tests = "@plumb/e2e::themed *"
snapshot = "dark-theme"
"#,
    )
    .unwrap();
    dir
}

fn run_info(dir: &Path, run: &str) -> plumb_protocol::timeline::Run {
    plumb_timeline::Store::open(dir.join("timelines"))
        .unwrap()
        .run_info(run)
        .unwrap()
}

#[tokio::test]
async fn a_test_whose_world_names_a_snapshot_is_restored_from_it_once_saved() {
    let Some(options) = browser() else { return };
    let dir = themed_repo();
    let c = Client::new(dir.path(), options);
    let port = serve().await;
    let test = "@plumb/e2e::themed page shows the theme";

    // Nothing has saved it: this session only builds it.
    let first = c.ok(Method::SessionNew, json!({"test": test})).await;
    let snapshot = &first["snapshot"];
    assert_eq!(snapshot["name"], "dark-theme", "{first}");
    assert_eq!(snapshot["setup"], "snap/theme.ts#dark", "{first}");
    assert_eq!(snapshot["restored"], false, "{first}");
    let key = SnapshotKey {
        name: "dark-theme".into(),
        setup: "snap/theme.ts#dark".into(),
        inputs: snapshot["inputs"].as_str().unwrap().into(),
    };
    assert_eq!(snapshot["id"], key.id(), "{first}");
    let s = first["session"].as_str().unwrap();
    c.open(s, &format!("http://127.0.0.1:{port}/?setup")).await;
    c.ok(
        Method::SnapshotSave,
        json!({"session": s, "name": key.name, "setup": key.setup, "inputs": key.inputs}),
    )
    .await;
    c.end(s).await;
    // Building the snapshot is not a run of the test.
    assert_eq!(
        run_info(dir.path(), first["run"].as_str().unwrap()).test,
        None
    );

    // Now the test's session starts from it.
    let second = c.ok(Method::SessionNew, json!({"test": test})).await;
    assert_eq!(second["snapshot"]["restored"], true, "{second}");
    assert_eq!(second["snapshot"]["id"], key.id(), "{second}");
    let s = second["session"].as_str().unwrap();
    c.open(s, &format!("http://127.0.0.1:{port}/")).await;
    assert_eq!(c.stored(s).await, ["Theme dark", "Cookie sid=abc"]);
    c.end(s).await;
    let run = second["run"].as_str().unwrap();
    assert_eq!(run_info(dir.path(), run).test.as_deref(), Some(test));
    let events = c.events(run).await;
    let restored = events
        .iter()
        .find(|e| e["body"]["event"] == "snapshot.restored")
        .unwrap_or_else(|| panic!("no snapshot.restored in {events:#?}"));
    assert_eq!(restored["body"]["id"], key.id());

    // A test the override does not name starts from an empty browser.
    let plain = c
        .ok(
            Method::SessionNew,
            json!({"test": "@plumb/e2e::plain page"}),
        )
        .await;
    assert!(plain.get("snapshot").is_none(), "{plain}");
    c.end(plain["session"].as_str().unwrap()).await;
}

/// Under a gated `[world]`, restore still answers its own pages: the gate
/// leaves them to restore's intercept and refuses nothing.
#[tokio::test]
async fn a_snapshot_is_restored_in_a_gated_world() {
    let Some(options) = browser() else { return };
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("plumb.toml"),
        "[world]\npass_through = [\"127.0.0.1:*\"]\n",
    )
    .unwrap();
    let c = Client::new(dir.path(), options);
    let port = serve().await;
    save(&c, port).await;

    let (s, run) = c.session().await;
    c.ok(
        Method::SnapshotRestore,
        json!({"session": s, "id": key().id()}),
    )
    .await;
    c.open(&s, &format!("http://127.0.0.1:{port}/")).await;
    assert_eq!(c.stored(&s).await, ["Theme dark", "Cookie sid=abc"]);
    c.end(&s).await;

    let events = c.events(&run).await;
    assert!(
        !events.iter().any(|e| e.to_string().contains("refused")),
        "{events:#?}"
    );
    let outcome = plumb_timeline::Store::open(dir.path().join("timelines"))
        .unwrap()
        .run_info(&run)
        .unwrap()
        .outcome;
    assert_eq!(outcome, RunOutcome::Pass);
}
