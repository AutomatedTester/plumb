//! Helpers shared by the browser tests.
#![allow(dead_code)] // Each test crate uses a different subset.

use std::{future::Future, time::Duration};

use plumb_browser::{
    bidi::BidiClient,
    browser::{Browser, LaunchOptions},
};
use serde_json::{json, Value};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    time::timeout,
};

/// Launches the browser `PLUMB_BROWSER` names (Chrome by default), or
/// `None` when it is missing and `PLUMB_REQUIRE_BROWSER` is unset.
pub async fn launch() -> Option<Browser> {
    match LaunchOptions::try_from_env() {
        Ok(options) => Some(within(Browser::launch(&options)).await.unwrap()),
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

pub async fn within<T>(f: impl Future<Output = T>) -> T {
    timeout(Duration::from_secs(60), f)
        .await
        .expect("timed out")
}

/// Serves `page(path, port)` as HTML for every request; returns the port.
/// The same port answers as `127.0.0.1` and `localhost`, two origins.
pub async fn serve(page: fn(&str, u16) -> String) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((mut tcp, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut buf = [0u8; 4096];
                let n = tcp.read(&mut buf).await.unwrap_or(0);
                let head = String::from_utf8_lossy(&buf[..n]);
                let path = head.split_whitespace().nth(1).unwrap_or("/").to_owned();
                let html = page(&path, port);
                let reply = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: text/html\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{html}",
                    html.len()
                );
                let _ = tcp.write_all(reply.as_bytes()).await;
            });
        }
    });
    port
}

/// A new user context and a tab in it.
pub async fn fresh(bidi: &BidiClient) -> (String, String) {
    let uc = within(bidi.command("browser.createUserContext", json!({})))
        .await
        .unwrap()["userContext"]
        .as_str()
        .unwrap()
        .to_owned();
    let ctx = within(bidi.command(
        "browsingContext.create",
        json!({"type": "tab", "userContext": uc}),
    ))
    .await
    .unwrap()["context"]
        .as_str()
        .unwrap()
        .to_owned();
    (uc, ctx)
}

pub async fn navigate(bidi: &BidiClient, context: &str, url: &str) {
    within(bidi.command(
        "browsingContext.navigate",
        json!({"context": context, "url": url, "wait": "complete"}),
    ))
    .await
    .unwrap();
    // chromedriver asks each page that has loaded for its state, and hears
    // nothing else until it answers. Chrome can call a page complete before
    // that, and a page being left for one that an intercept holds does not
    // answer: a second navigation at once can stop chromedriver for good.
    let loaded = "new Promise((loaded) => document.readyState === 'complete' ? loaded('') \
                  : addEventListener('load', () => loaded('')))";
    eval(bidi, context, loaded).await;
}

/// Evaluates `expression` (awaiting a promise) in `context`; its value
/// must be a string, a number or a boolean.
pub async fn eval(bidi: &BidiClient, context: &str, expression: &str) -> Value {
    let r = within(bidi.command(
        "script.evaluate",
        json!({"expression": expression, "target": {"context": context}, "awaitPromise": true}),
    ))
    .await
    .unwrap();
    assert_eq!(r["type"], "success", "{expression}: {r}");
    r["result"]["value"].clone()
}

/// The first child browsing context of `context`.
pub async fn child(bidi: &BidiClient, context: &str) -> String {
    let tree = within(bidi.command("browsingContext.getTree", json!({"root": context})))
        .await
        .unwrap();
    tree["contexts"][0]["children"][0]["context"]
        .as_str()
        .unwrap_or_else(|| panic!("no child frame: {tree}"))
        .to_owned()
}
