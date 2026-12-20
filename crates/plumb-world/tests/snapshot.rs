//! Saving a user context's browser state and putting it back into a fresh
//! one, against a real browser (Chrome or Firefox). See `support::launch`.

mod support;

use plumb_protocol::protocol::{KeyPath, SameSite, SnapshotState};
use plumb_world::snapshot::{capture, restore};
use serde_json::json;
use support::{child, eval, fresh, launch, navigate, serve, within};

/// `/` holds a frame from the other origin (`localhost` for `127.0.0.1`);
/// every other path is an empty page.
fn site(path: &str, port: u16) -> String {
    if path == "/" {
        format!("<title>app</title><iframe src=\"http://localhost:{port}/frame\"></iframe>")
    } else {
        "<title>page</title>".into()
    }
}

/// What the app stores: a cookie, local and session storage on both
/// origins, and an IndexedDB database with an in-line keyed store (with an
/// index and a key generator) and an out-of-line keyed one.
const SETUP_TOP: &str = r#"(async () => {
  document.cookie = "who=ada; path=/";
  document.cookie = "theme=dark; path=/; max-age=86400; samesite=strict";
  localStorage.setItem("runs", "2");
  sessionStorage.setItem("tab", "runs");
  await new Promise((done, fail) => {
    const open = indexedDB.open("app", 3);
    open.onupgradeneeded = () => {
      const db = open.result;
      const runs = db.createObjectStore("runs", { keyPath: "id", autoIncrement: true });
      runs.createIndex("by_outcome", "outcome", { unique: false });
      runs.createIndex("by_tags", "tags", { multiEntry: true });
      db.createObjectStore("notes");
    };
    open.onerror = () => fail(open.error);
    open.onsuccess = () => {
      const db = open.result;
      const tx = db.transaction(["runs", "notes"], "readwrite");
      tx.objectStore("runs").put({ outcome: "pass", tags: ["a"] });
      tx.objectStore("runs").put({ outcome: "fail", tags: ["a", "b"], nested: { n: 1.5, none: null } });
      tx.objectStore("notes").put("first", ["k", 1]);
      tx.oncomplete = () => { db.close(); done(); };
      tx.onerror = () => fail(tx.error);
    };
  });
  return "ok";
})()"#;

/// A frame from another site gets storage partitioned under the page's
/// site, which a snapshot does not keep (its origins are first-party).
const SETUP_FRAME: &str = r#"localStorage.setItem("frame", "yes"); "ok""#;

/// A second tab, at the other origin as a top-level page.
const SETUP_SECOND: &str =
    r#"localStorage.setItem("second", "tab"); sessionStorage.setItem("s2", "1"); "ok""#;

/// Reads back everything `SETUP_TOP` stored, as the app would see it.
const READ_TOP: &str = r#"(async () => {
  const db = await new Promise((done, fail) => {
    const open = indexedDB.open("app");
    open.onsuccess = () => done(open.result);
    open.onerror = () => fail(open.error);
  });
  const tx = db.transaction(["runs", "notes"], "readonly");
  const get = (req) => new Promise((done) => { req.onsuccess = () => done(req.result); });
  const runs = tx.objectStore("runs");
  const out = {
    version: db.version,
    cookie: document.cookie.split("; ").sort().join("; "),
    runs: await get(runs.getAll()),
    fails: await get(runs.index("by_outcome").getAll("fail")),
    tagged_b: await get(runs.index("by_tags").getAllKeys("b")),
    note: await get(tx.objectStore("notes").get(["k", 1])),
    local: localStorage.getItem("runs"),
    session: sessionStorage.getItem("tab"),
  };
  const next = await new Promise((done) => {
    const w = db.transaction("runs", "readwrite");
    const r = w.objectStore("runs").add({ outcome: "new", tags: [] });
    r.onsuccess = () => done(r.result);
  });
  out.next_key = next;
  db.close();
  return JSON.stringify(out);
})()"#;

const READ_SECOND: &str = r#"JSON.stringify([localStorage.getItem("second"), sessionStorage.getItem("s2"), localStorage.getItem("frame")])"#;

#[tokio::test]
async fn a_restored_user_context_starts_with_the_saved_state() {
    let Some(browser) = launch().await else {
        return;
    };
    let bidi = browser.bidi();
    let port = serve(site).await;
    let app = format!("http://127.0.0.1:{port}/");

    let (saved_uc, saved_ctx) = fresh(bidi).await;
    navigate(bidi, &saved_ctx, &app).await;
    assert_eq!(eval(bidi, &saved_ctx, SETUP_TOP).await, "ok");
    let frame = child(bidi, &saved_ctx).await;
    assert_eq!(eval(bidi, &frame, SETUP_FRAME).await, "ok");
    let expected = eval(bidi, &saved_ctx, READ_TOP).await;

    // READ_TOP added a record; save from a context that has not.
    let (uc, ctx) = fresh(bidi).await;
    navigate(bidi, &ctx, &app).await;
    eval(bidi, &ctx, SETUP_TOP).await;
    eval(bidi, &child(bidi, &ctx).await, SETUP_FRAME).await;
    let second = within(bidi.command(
        "browsingContext.create",
        json!({"type": "tab", "userContext": uc}),
    ))
    .await
    .unwrap()["context"]
        .as_str()
        .unwrap()
        .to_owned();
    let other = format!("http://localhost:{port}/page");
    navigate(bidi, &second, &other).await;
    assert_eq!(eval(bidi, &second, SETUP_SECOND).await, "ok");
    let state = within(capture(bidi, &uc)).await.unwrap();

    // The state survives being stored as JSON.
    let text = serde_json::to_string(&state).unwrap();
    let state: SnapshotState = serde_json::from_str(&text).unwrap();

    let origins: Vec<&str> = state.origins.iter().map(|o| o.origin.as_str()).collect();
    assert_eq!(
        origins,
        [
            format!("http://127.0.0.1:{port}"),
            format!("http://localhost:{port}")
        ]
    );
    let top = &state.origins[0];
    assert_eq!(top.local_storage["runs"], "2");
    assert_eq!(top.session_storage["tab"], "runs");
    assert_eq!(top.indexed_db.len(), 1);
    let db = &top.indexed_db[0];
    assert_eq!((db.name.as_str(), db.version), ("app", 3));
    let runs = db.stores.iter().find(|s| s.name == "runs").unwrap();
    assert_eq!(runs.key_path, Some(KeyPath::One("id".into())));
    assert!(runs.auto_increment);
    assert_eq!(runs.indexes.len(), 2);
    assert_eq!(runs.records.len(), 2);
    assert_eq!(runs.records[1].key, json!(2));
    let notes = db.stores.iter().find(|s| s.name == "notes").unwrap();
    assert_eq!(notes.key_path, None);
    assert_eq!(notes.records[0].key, json!(["k", 1]));
    let second_origin = &state.origins[1];
    assert_eq!(
        second_origin.local_storage,
        [("second".to_string(), "tab".to_string())].into()
    );
    assert_eq!(second_origin.session_storage["s2"], "1");
    let mut cookies: Vec<(&str, SameSite, bool)> = state
        .cookies
        .iter()
        .map(|c| (c.name.as_str(), c.same_site, c.expires_in.is_some()))
        .collect();
    cookies.sort_by_key(|c| c.0);
    assert_eq!(
        cookies,
        [
            ("theme", SameSite::Strict, true),
            ("who", SameSite::Default, false)
        ]
    );

    let (fresh_uc, fresh_ctx) = fresh(bidi).await;
    within(restore(bidi, &fresh_uc, &fresh_ctx, &state))
        .await
        .unwrap();
    navigate(bidi, &fresh_ctx, &app).await;
    // Compared as JSON: object fields come back in sorted order.
    let parse = |v: serde_json::Value| -> serde_json::Value {
        serde_json::from_str(v.as_str().unwrap()).unwrap()
    };
    assert_eq!(
        parse(eval(bidi, &fresh_ctx, READ_TOP).await),
        parse(expected)
    );
    // Session storage belongs to a tab: every saved tab's comes back in
    // the one the test drives.
    navigate(bidi, &fresh_ctx, &other).await;
    assert_eq!(
        eval(bidi, &fresh_ctx, READ_SECOND).await,
        r#"["tab","1",null]"#
    );
    // The state went only where it was put.
    assert_eq!(
        within(capture(bidi, &saved_uc))
            .await
            .unwrap()
            .cookies
            .len(),
        2
    );
    let (empty_uc, _) = fresh(bidi).await;
    assert_eq!(
        within(capture(bidi, &empty_uc)).await.unwrap(),
        SnapshotState::default()
    );
    within(browser.close()).await.unwrap();
}

#[tokio::test]
async fn restoring_runs_no_app_code() {
    let Some(browser) = launch().await else {
        return;
    };
    let bidi = browser.bidi();
    // Any page the server sends would count a visit in local storage.
    let port = serve(|_, _| {
        "<script>localStorage.setItem('visits', String(Number(localStorage.getItem('visits') || 0) + 1))</script>".into()
    })
    .await;
    let app = format!("http://127.0.0.1:{port}/");
    let (uc, ctx) = fresh(bidi).await;
    navigate(bidi, &ctx, &app).await;
    let state = within(capture(bidi, &uc)).await.unwrap();
    assert_eq!(state.origins[0].local_storage["visits"], "1");
    let (fresh_uc, fresh_ctx) = fresh(bidi).await;
    within(restore(bidi, &fresh_uc, &fresh_ctx, &state))
        .await
        .unwrap();
    navigate(bidi, &fresh_ctx, &app).await;
    assert_eq!(
        eval(bidi, &fresh_ctx, "localStorage.getItem('visits')").await,
        "2"
    );
    within(browser.close()).await.unwrap();
}

#[tokio::test]
async fn an_empty_state_restores_to_nothing() {
    let Some(browser) = launch().await else {
        return;
    };
    let bidi = browser.bidi();
    let (uc, ctx) = fresh(bidi).await;
    within(restore(bidi, &uc, &ctx, &SnapshotState::default()))
        .await
        .unwrap();
    assert_eq!(
        within(capture(bidi, &uc)).await.unwrap(),
        SnapshotState::default()
    );
    within(browser.close()).await.unwrap();
}

/// Cookies as BiDi reports them, without what only says how the browser
/// stored them.
async fn cookies(bidi: &plumb_browser::bidi::BidiClient, uc: &str) -> Vec<serde_json::Value> {
    let r = within(bidi.command(
        "storage.getCookies",
        json!({"partition": {"type": "storageKey", "userContext": uc}}),
    ))
    .await
    .unwrap();
    let mut out: Vec<serde_json::Value> = r["cookies"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| {
            let mut c = c.clone();
            let o = c.as_object_mut().unwrap();
            o.retain(|k, _| !k.starts_with("goog:") && k != "size");
            c
        })
        .collect();
    out.sort_by_key(|c| c["name"].to_string());
    out
}

#[tokio::test]
async fn restored_cookies_keep_every_attribute() {
    let Some(browser) = launch().await else {
        return;
    };
    let bidi = browser.bidi();
    let port = serve(|_, _| "<title>c</title>".into()).await;
    let (uc, ctx) = fresh(bidi).await;
    navigate(bidi, &ctx, &format!("http://127.0.0.1:{port}/")).await;
    eval(bidi, &ctx, "document.cookie = 'plain=1; path=/'; 1").await;
    for cookie in [
        json!({"name": "secret", "value": {"type": "string", "value": "s"}, "domain": "127.0.0.1",
               "path": "/", "httpOnly": true, "secure": false, "sameSite": "lax", "expiry": 4102444800u64}),
        json!({"name": "wide", "value": {"type": "string", "value": "w"}, "domain": ".plumb.test",
               "path": "/app", "httpOnly": false, "secure": true, "sameSite": "none"}),
    ] {
        within(bidi.command(
            "storage.setCookie",
            json!({"cookie": cookie, "partition": {"type": "storageKey", "userContext": uc}}),
        ))
        .await
        .unwrap();
    }
    let state = within(capture(bidi, &uc)).await.unwrap();
    let (fresh_uc, fresh_ctx) = fresh(bidi).await;
    within(restore(bidi, &fresh_uc, &fresh_ctx, &state))
        .await
        .unwrap();
    let (mut restored, mut saved) = (cookies(bidi, &fresh_uc).await, cookies(bidi, &uc).await);
    // A restored cookie expires as long after the restore as it had left
    // at the save, so its expiry can be a second or two later.
    let expiry = |c: &mut Vec<serde_json::Value>| -> Vec<Option<u64>> {
        c.iter_mut()
            .map(|c| {
                c.as_object_mut()
                    .unwrap()
                    .remove("expiry")
                    .and_then(|e| e.as_u64())
            })
            .collect()
    };
    let (restored_expiry, saved_expiry) = (expiry(&mut restored), expiry(&mut saved));
    assert_eq!(restored, saved);
    assert_eq!(restored_expiry.len(), saved_expiry.len());
    for (r, s) in restored_expiry.iter().zip(&saved_expiry) {
        match (r, s) {
            (Some(r), Some(s)) => assert!((*s..=s + 5).contains(r), "restored {r}, saved {s}"),
            _ => assert_eq!(r, s),
        }
    }
    within(browser.close()).await.unwrap();
}

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

#[tokio::test]
async fn a_restored_cookie_gets_the_time_it_had_left_when_saved() {
    let Some(browser) = launch().await else {
        return;
    };
    let bidi = browser.bidi();
    // Saved long ago: an absolute expiry would be in the past by now.
    let state: SnapshotState = serde_json::from_value(json!({
        "cookies": [{"name": "sid", "value": "s", "domain": "127.0.0.1", "path": "/",
                     "http_only": true, "secure": false, "same_site": "lax", "expires_in": 3600}],
        "origins": [],
    }))
    .unwrap();
    let (uc, ctx) = fresh(bidi).await;
    let before = now();
    within(restore(bidi, &uc, &ctx, &state)).await.unwrap();
    let after = now();
    let got = cookies(bidi, &uc).await;
    assert_eq!(got.len(), 1, "{got:?}");
    let expiry = got[0]["expiry"].as_u64().unwrap();
    assert!(
        (before + 3600..=after + 3601).contains(&expiry),
        "expiry {expiry} not an hour after {before}..{after}"
    );
    let again = within(capture(bidi, &uc)).await.unwrap();
    let left = again.cookies[0].expires_in.unwrap();
    assert!((3590..=3600).contains(&left), "{left} seconds left");
    within(browser.close()).await.unwrap();
}

#[tokio::test]
async fn a_record_the_browser_refuses_fails_the_restore_instead_of_hanging() {
    let Some(browser) = launch().await else {
        return;
    };
    let bidi = browser.bidi();
    let port = serve(|_, _| "<title>x</title>".into()).await;
    let state: SnapshotState = serde_json::from_value(json!({
        "cookies": [],
        "origins": [{
            "origin": format!("http://127.0.0.1:{port}"),
            "local_storage": {}, "session_storage": {},
            "indexed_db": [{"name": "db", "version": 1, "stores": [{
                "name": "s", "key_path": null, "auto_increment": false, "indexes": [],
                // An object is not a valid IndexedDB key.
                "records": [{"key": {"not": "a key"}, "value": 1}],
            }]}],
        }],
    }))
    .unwrap();
    let (uc, ctx) = fresh(bidi).await;
    let err = within(restore(bidi, &uc, &ctx, &state)).await.unwrap_err();
    assert!(
        matches!(&err, plumb_protocol::tool::ToolError::Internal(m) if m.contains("127.0.0.1")),
        "{err:?}"
    );
    within(browser.close()).await.unwrap();
}

#[tokio::test]
async fn a_value_json_cannot_hold_is_a_tool_error_naming_where_it_is() {
    let Some(browser) = launch().await else {
        return;
    };
    let bidi = browser.bidi();
    let port = serve(|_, _| "<title>x</title>".into()).await;
    let (uc, ctx) = fresh(bidi).await;
    navigate(bidi, &ctx, &format!("http://127.0.0.1:{port}/")).await;
    eval(
        bidi,
        &ctx,
        r#"new Promise((ok) => {
            const open = indexedDB.open("dates", 1);
            open.onupgradeneeded = () => open.result.createObjectStore("when");
            open.onsuccess = () => {
              const tx = open.result.transaction("when", "readwrite");
              tx.objectStore("when").put(new Date(0), "epoch");
              tx.oncomplete = () => { open.result.close(); ok("ok"); };
            };
          })"#,
    )
    .await;
    let err = within(capture(bidi, &uc)).await.unwrap_err();
    assert!(
        matches!(&err, plumb_protocol::tool::ToolError::Internal(m)
            if m.contains("dates") && m.contains("when") && m.contains("epoch")),
        "{err:?}"
    );
    within(browser.close()).await.unwrap();
}

#[tokio::test]
async fn an_app_that_replaces_builtins_does_not_change_the_snapshot() {
    let Some(browser) = launch().await else {
        return;
    };
    let bidi = browser.bidi();
    let port = serve(|_, _| {
        "<script>localStorage.setItem('k', 'v'); JSON.stringify = () => 'nope'; \
         Storage.prototype.getItem = () => 'lie';</script>"
            .into()
    })
    .await;
    let (uc, ctx) = fresh(bidi).await;
    navigate(bidi, &ctx, &format!("http://127.0.0.1:{port}/")).await;
    let state = within(capture(bidi, &uc)).await.unwrap();
    assert_eq!(state.origins[0].local_storage["k"], "v");
    within(browser.close()).await.unwrap();
}
