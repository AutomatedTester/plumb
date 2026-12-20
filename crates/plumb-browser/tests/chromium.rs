//! The Chromium session against a real headless Chrome.
//!
//! These need chromedriver and a Chrome of the same major version (see
//! `LaunchOptions::from_env`). Without them each test says so and passes,
//! unless `PLUMB_REQUIRE_BROWSER` is set, as it is in CI, where a missing
//! browser fails the run.

use std::{future::Future, time::Duration};

use plumb_browser::{
    chromium::{Chromium, LaunchOptions},
    BrowserSession,
};
use plumb_protocol::{
    protocol::{LogLevel, ProbeMessage},
    tool::ToolError,
};
use serde_json::json;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    time::timeout,
};

async fn launch() -> Option<Chromium> {
    let Some(options) = LaunchOptions::from_env() else {
        assert!(
            std::env::var_os("PLUMB_REQUIRE_BROWSER").is_none(),
            "PLUMB_REQUIRE_BROWSER is set but no chromedriver was found"
        );
        eprintln!("skipped: no chromedriver (set PLUMB_CHROMEDRIVER)");
        return None;
    };
    Some(within(Chromium::launch(&options)).await.unwrap())
}

async fn within<T>(f: impl Future<Output = T>) -> T {
    timeout(Duration::from_secs(60), f)
        .await
        .expect("timed out")
}

/// Serves `html` for every request and returns the server's URL.
async fn serve(html: &'static str) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((mut tcp, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut buf = [0u8; 4096];
                let _ = tcp.read(&mut buf).await;
                let reply = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: text/html\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{html}",
                    html.len()
                );
                let _ = tcp.write_all(reply.as_bytes()).await;
            });
        }
    });
    format!("http://{addr}/")
}

#[tokio::test]
async fn navigate_loads_the_page_in_the_sessions_context() {
    let Some(browser) = launch().await else {
        return;
    };
    let url = serve("<title>hello</title><p>hello</p>").await;
    within(browser.navigate(&url)).await.unwrap();
    let tree = within(browser.bidi().command(
        "browsingContext.getTree",
        json!({"root": browser.context()}),
    ))
    .await
    .unwrap();
    assert_eq!(tree["contexts"][0]["url"], url.as_str());
    within(browser.close()).await.unwrap();
}

#[tokio::test]
async fn a_failed_navigation_is_a_tool_error() {
    let Some(browser) = launch().await else {
        return;
    };
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    drop(listener);
    let err = within(browser.navigate(&format!("http://{addr}/")))
        .await
        .unwrap_err();
    assert!(matches!(err, ToolError::Internal(_)), "{err:?}");
    within(browser.close()).await.unwrap();
}

#[tokio::test]
async fn the_preload_script_runs_first_and_its_messages_reach_the_daemon() {
    let Some(browser) = launch().await else {
        return;
    };
    within(browser.add_preload_script(
        "(send) => send({type: 'log', level: 'info', text: 'page ran first: ' + (globalThis.pageRan === true)})",
    ))
    .await
    .unwrap();
    let url = serve("<script>globalThis.pageRan = true</script>").await;
    within(browser.navigate(&url)).await.unwrap();
    let message = within(browser.next_probe_message()).await.unwrap();
    assert_eq!(
        message,
        ProbeMessage::Log {
            level: LogLevel::Info,
            text: "page ran first: false".into()
        }
    );
    within(browser.close()).await.unwrap();
}

#[tokio::test]
async fn a_message_that_is_not_a_probe_message_is_a_tool_error() {
    let Some(browser) = launch().await else {
        return;
    };
    within(browser.add_preload_script("(send) => send({type: 'nonsense'})"))
        .await
        .unwrap();
    within(browser.navigate(&serve("<p>x</p>").await))
        .await
        .unwrap();
    let err = within(browser.next_probe_message()).await.unwrap_err();
    assert!(matches!(err, ToolError::Internal(_)), "{err:?}");
    within(browser.close()).await.unwrap();
}

#[tokio::test]
async fn probe_call_reaches_the_probe_hook_and_returns_its_reply() {
    let Some(browser) = launch().await else {
        return;
    };
    within(browser.add_preload_script(
        "() => { globalThis.__plumbProbe = { call: async (c) => ({ echo: c, depth: { a: [1, { b: 2 }] } }) } }",
    ))
    .await
    .unwrap();
    within(browser.navigate(&serve("<p>x</p>").await))
        .await
        .unwrap();
    let reply = within(browser.probe_call(json!({"type": "hitTest", "x": 1.5, "y": 2})))
        .await
        .unwrap();
    assert_eq!(
        reply,
        json!({"echo": {"type": "hitTest", "x": 1.5, "y": 2}, "depth": {"a": [1, {"b": 2}]}})
    );
    within(browser.close()).await.unwrap();
}

#[tokio::test]
async fn perform_input_dispatches_pointer_actions_to_the_page() {
    let Some(browser) = launch().await else {
        return;
    };
    within(browser.add_preload_script("(send) => { globalThis.__send = send }"))
        .await
        .unwrap();
    let url = serve(
        "<button style='position:fixed;left:0;top:0;width:200px;height:200px' \
         onclick=\"__send({type:'log',level:'info',text:'clicked'})\">Go</button>",
    )
    .await;
    within(browser.navigate(&url)).await.unwrap();
    within(browser.perform_input(json!([{
        "type": "pointer", "id": "mouse",
        "actions": [
            {"type": "pointerMove", "x": 50, "y": 50},
            {"type": "pointerDown", "button": 0},
            {"type": "pointerUp", "button": 0}
        ]
    }])))
    .await
    .unwrap();
    let message = within(browser.next_probe_message()).await.unwrap();
    assert_eq!(
        message,
        ProbeMessage::Log {
            level: LogLevel::Info,
            text: "clicked".into()
        }
    );
    within(browser.close()).await.unwrap();
}

#[tokio::test]
async fn capture_frame_returns_a_png() {
    let Some(browser) = launch().await else {
        return;
    };
    within(browser.navigate(&serve("<p>frame</p>").await))
        .await
        .unwrap();
    let png = within(browser.capture_frame()).await.unwrap();
    assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
    within(browser.close()).await.unwrap();
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn dropping_the_session_without_closing_still_stops_chrome() {
    let Some(browser) = launch().await else {
        return;
    };
    let pid = browser
        .browser_pid()
        .expect("chromedriver reports Chrome's pid");
    drop(browser);
    // Chrome exits asynchronously; bound the wait rather than sleep.
    within(async {
        while is_running(pid) {
            tokio::task::yield_now().await;
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await;
}

#[cfg(target_os = "linux")]
fn is_running(pid: u32) -> bool {
    // A zombie has exited; it only waits for its parent to reap it.
    std::fs::read_to_string(format!("/proc/{pid}/stat"))
        .map(|stat| {
            let state = stat.rsplit(')').next().unwrap_or("").trim_start();
            !state.starts_with('Z')
        })
        .unwrap_or(false)
}
