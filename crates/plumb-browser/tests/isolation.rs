//! Tabs in user contexts of their own, against a real headless browser
//! (Chrome or Firefox): each test gets its own cookies and storage, and
//! its probe's messages.
//!
//! These need a browser; see `support::launch`.

mod support;

use std::sync::Arc;

use plumb_browser::BrowserSession;
use plumb_protocol::protocol::{LogLevel, ProbeMessage};
use serde_json::json;
use support::{launch, serve, within};

fn log(text: &str) -> ProbeMessage {
    ProbeMessage::Log {
        level: LogLevel::Info,
        text: text.into(),
    }
}

async fn eval(tab: &plumb_browser::browser::Tab, expression: &str) -> serde_json::Value {
    let r = within(tab.bidi().command(
        "script.evaluate",
        json!({"expression": expression, "target": {"context": tab.context()}, "awaitPromise": true}),
    ))
    .await
    .unwrap();
    assert_eq!(r["type"], "success", "{r}");
    r["result"]["value"].clone()
}

#[tokio::test]
async fn tabs_in_their_own_user_contexts_share_no_cookies_or_storage() {
    let Some(browser) = launch().await else {
        return;
    };
    let browser = Arc::new(browser);
    let url = serve("<title>store</title>").await;
    let a = within(browser.isolated()).await.unwrap();
    let b = within(browser.isolated()).await.unwrap();
    assert_ne!(a.user_context(), b.user_context());
    assert_ne!(a.context(), b.context());

    within(a.navigate(&url)).await.unwrap();
    eval(
        &a,
        "localStorage.setItem('k', 'a'); document.cookie = 'c=a; path=/'; 1",
    )
    .await;
    within(b.navigate(&url)).await.unwrap();
    assert_eq!(
        eval(
            &b,
            "JSON.stringify([localStorage.getItem('k'), document.cookie])"
        )
        .await,
        r#"[null,""]"#
    );
    assert_eq!(
        eval(
            &a,
            "JSON.stringify([localStorage.getItem('k'), document.cookie])"
        )
        .await,
        r#"["a","c=a"]"#
    );

    within(a.close()).await.unwrap();
    within(b.close()).await.unwrap();
    Arc::into_inner(browser).unwrap().close().await.unwrap();
}

#[tokio::test]
async fn each_tab_reads_only_its_own_probe_messages() {
    let Some(browser) = launch().await else {
        return;
    };
    let browser = Arc::new(browser);
    let url = serve("<title>probe</title>").await;
    let a = within(browser.isolated()).await.unwrap();
    let b = within(browser.isolated()).await.unwrap();
    for (session, name) in [
        (&*browser as &dyn BrowserSession, "main"),
        (&a, "a"),
        (&b, "b"),
    ] {
        within(session.add_preload_script(&format!(
            "(send) => send({{type: 'log', level: 'info', text: '{name}'}})"
        )))
        .await
        .unwrap();
    }
    // The tabs load first, so a session that took any message would read
    // another's before its own.
    within(b.navigate(&url)).await.unwrap();
    within(a.navigate(&url)).await.unwrap();
    within(browser.navigate(&url)).await.unwrap();
    assert_eq!(
        within(browser.next_probe_message()).await.unwrap(),
        log("main")
    );
    assert_eq!(within(a.next_probe_message()).await.unwrap(), log("a"));
    assert_eq!(within(b.next_probe_message()).await.unwrap(), log("b"));

    within(a.close()).await.unwrap();
    within(b.close()).await.unwrap();
    Arc::into_inner(browser).unwrap().close().await.unwrap();
}

#[tokio::test]
async fn a_tab_drives_input_frames_and_the_probe_in_its_own_context() {
    let Some(browser) = launch().await else {
        return;
    };
    let browser = Arc::new(browser);
    let tab = within(browser.isolated()).await.unwrap();
    within(tab.add_preload_script(
        "(send) => { globalThis.__plumbProbe = { call: (c) => ({ echo: c.type, href: location.pathname }) }; }",
    ))
    .await
    .unwrap();
    let url = serve("<button onclick=\"document.title='clicked'\" style=\"position:fixed;left:0;top:0;width:100px;height:100px\">b</button>").await;
    within(tab.navigate(&url)).await.unwrap();
    let reply = within(tab.probe_call(json!({"type": "snapshot"})))
        .await
        .unwrap();
    assert_eq!(reply, json!({"echo": "snapshot", "href": "/"}));
    within(tab.perform_input(json!([{
        "type": "pointer", "id": "mouse",
        "actions": [
            {"type": "pointerMove", "x": 50, "y": 50},
            {"type": "pointerDown", "button": 0},
            {"type": "pointerUp", "button": 0},
        ],
    }])))
    .await
    .unwrap();
    assert_eq!(eval(&tab, "document.title").await, "clicked");
    let png = within(tab.capture_frame()).await.unwrap();
    assert_eq!(&png[..4], b"\x89PNG");

    within(tab.close()).await.unwrap();
    Arc::into_inner(browser).unwrap().close().await.unwrap();
}

#[tokio::test]
async fn closing_a_tab_removes_its_user_context() {
    let Some(browser) = launch().await else {
        return;
    };
    let browser = Arc::new(browser);
    let tab = within(browser.isolated()).await.unwrap();
    let user_context = tab.user_context().to_owned();
    let listed = |r: &serde_json::Value| {
        r["userContexts"]
            .as_array()
            .unwrap()
            .iter()
            .any(|u| u["userContext"] == user_context.as_str())
    };
    let before = within(browser.bidi().command("browser.getUserContexts", json!({})))
        .await
        .unwrap();
    assert!(listed(&before), "{before}");
    within(tab.close()).await.unwrap();
    let after = within(browser.bidi().command("browser.getUserContexts", json!({})))
        .await
        .unwrap();
    assert!(!listed(&after), "{after}");
    Arc::into_inner(browser).unwrap().close().await.unwrap();
}

#[tokio::test]
async fn dropping_a_tab_removes_its_user_context_and_lets_the_browser_close() {
    let Some(browser) = launch().await else {
        return;
    };
    let browser = Arc::new(browser);
    let tab = within(browser.isolated()).await.unwrap();
    let user_context = tab.user_context().to_owned();
    drop(tab);
    // Commands on one connection are answered in order of arrival here,
    // and the drop sent its command first.
    let after = within(browser.bidi().command("browser.getUserContexts", json!({})))
        .await
        .unwrap();
    assert!(
        !after["userContexts"]
            .as_array()
            .unwrap()
            .iter()
            .any(|u| u["userContext"] == user_context.as_str()),
        "{after}"
    );
    // The drop keeps no hold on the browser.
    Arc::into_inner(browser).unwrap().close().await.unwrap();
}

#[tokio::test]
async fn a_popup_in_the_tabs_user_context_runs_its_probe_too() {
    let Some(browser) = launch().await else {
        return;
    };
    let browser = Arc::new(browser);
    let tab = within(browser.isolated()).await.unwrap();
    within(tab.add_preload_script(
        "(send) => location.protocol !== 'http:' || send({type: 'log', level: 'info', text: location.search || 'opener'})",
    ))
    .await
    .unwrap();
    // A popup needs a user gesture: a click on a link that opens one.
    // Firefox also runs preload scripts in a popup's first, blank document.
    let url = serve(
        "<a href=\"?popup\" target=\"_blank\" style=\"position:fixed;left:0;top:0;width:100px;height:100px\">open</a>",
    )
    .await;
    within(tab.navigate(&url)).await.unwrap();
    within(tab.perform_input(json!([{
        "type": "pointer", "id": "mouse",
        "actions": [
            {"type": "pointerMove", "x": 50, "y": 50},
            {"type": "pointerDown", "button": 0},
            {"type": "pointerUp", "button": 0},
        ],
    }])))
    .await
    .unwrap();
    assert_eq!(
        within(tab.next_probe_message()).await.unwrap(),
        log("opener")
    );
    assert_eq!(
        within(tab.next_probe_message()).await.unwrap(),
        log("?popup")
    );
    within(tab.close()).await.unwrap();
    Arc::into_inner(browser).unwrap().close().await.unwrap();
}

/// Serves a page holding one frame: `/` (any query) is the page, anything
/// else the frame.
async fn serve_framed() -> String {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((mut tcp, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut buf = [0u8; 4096];
                let n = tcp.read(&mut buf).await.unwrap_or(0);
                let head = String::from_utf8_lossy(&buf[..n]);
                let path = head.split(' ').nth(1).unwrap_or("/");
                let html = if path == "/" || path.starts_with("/?") {
                    "<iframe src=\"/frame\"></iframe>"
                } else {
                    "<p>frame</p>"
                };
                let reply = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: text/html\r\ncache-control: no-store\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{html}",
                    html.len()
                );
                let _ = tcp.write_all(reply.as_bytes()).await;
            });
        }
    });
    format!("http://{addr}/")
}

#[tokio::test]
async fn each_tab_reads_only_the_events_of_its_own_page_and_frames() {
    let Some(browser) = launch().await else {
        return;
    };
    let browser = Arc::new(browser);
    let url = serve_framed().await;
    let a = within(browser.isolated()).await.unwrap();
    let b = within(browser.isolated()).await.unwrap();
    let requests = |e: &plumb_browser::bidi::BidiEvent| e.method == "network.beforeRequestSent";
    let mut seen_a = a.events_where(requests);
    let mut seen_b = b.events_where(requests);
    within(browser.bidi().command(
        "session.subscribe",
        json!({"events": ["network.beforeRequestSent"], "contexts": [a.context(), b.context()]}),
    ))
    .await
    .unwrap();

    within(a.navigate(&format!("{url}?a"))).await.unwrap();
    within(b.navigate(&format!("{url}?b"))).await.unwrap();
    // A page's load waits for its frame's, so both frames have loaded.
    // A command's reply is a barrier: every event sent before it is queued.
    within(browser.bidi().command("browsingContext.getTree", json!({})))
        .await
        .unwrap();

    let drain = |rx: &mut tokio::sync::mpsc::UnboundedReceiver<plumb_browser::bidi::BidiEvent>| {
        let mut urls = Vec::new();
        while let Ok(e) = rx.try_recv() {
            let url = e.params["request"]["url"]
                .as_str()
                .unwrap_or_default()
                .to_owned();
            let path = url.split_once("//").map_or("", |(_, rest)| rest);
            let path = path.split_once('/').map_or("", |(_, p)| p);
            // Firefox asks for a favicon on its own.
            if path != "favicon.ico" {
                urls.push(path.to_owned());
            }
        }
        urls.sort();
        urls
    };
    assert_eq!(drain(&mut seen_a), ["?a", "frame"]);
    assert_eq!(drain(&mut seen_b), ["?b", "frame"]);

    within(a.close()).await.unwrap();
    within(b.close()).await.unwrap();
    Arc::into_inner(browser).unwrap().close().await.unwrap();
}

#[tokio::test]
async fn every_tab_of_a_browser_is_visible_so_none_is_throttled() {
    let Some(browser) = launch().await else {
        return;
    };
    let browser = Arc::new(browser);
    let url = serve("<title>shown</title>").await;
    let a = within(browser.isolated()).await.unwrap();
    let b = within(browser.isolated()).await.unwrap();
    within(a.navigate(&url)).await.unwrap();
    within(b.navigate(&url)).await.unwrap();
    // A hidden page's timers and frames are throttled, so a test in it
    // would run slower than one alone in its browser.
    for tab in [&a, &b] {
        assert_eq!(eval(tab, "document.visibilityState").await, "visible");
    }
    within(a.close()).await.unwrap();
    within(b.close()).await.unwrap();
    Arc::into_inner(browser).unwrap().close().await.unwrap();
}
