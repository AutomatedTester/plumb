//! The idle probe (`probe/web/generated/idle.js`) in a real browser (Chrome,
//! or Firefox with `PLUMB_BROWSER=firefox`), driven only through Plumb's own
//! WebDriver BiDi driver, settling the way the action pipeline does.
//!
//! These need that browser (see `LaunchOptions::try_from_env`). Without it
//! a test says so and passes, unless `PLUMB_REQUIRE_BROWSER` is set, as it
//! is in CI.

use std::time::Duration;

use plumb_act::{settle, SettleFrom};
use plumb_browser::{
    browser::{Browser, BrowserKind, LaunchOptions},
    BrowserSession,
};
use serde_json::{json, Value};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    time::timeout,
};

const IDLE_PROBE: &str = include_str!("../../../probe/web/generated/idle.js");

/// The ceiling an action settles within.
const CEILING: Duration = Duration::from_secs(10);

async fn launch() -> Option<Browser> {
    let options = match LaunchOptions::try_from_env() {
        Ok(options) => options,
        Err(missing) => {
            assert!(
                std::env::var_os("PLUMB_REQUIRE_BROWSER").is_none(),
                "PLUMB_REQUIRE_BROWSER is set but {missing}"
            );
            eprintln!("skipped: {missing}");
            return None;
        }
    };
    let browser = within(Browser::launch(&options)).await.unwrap();
    // The idle probe in every document, frames included, the way the
    // daemon's preload installs it.
    within(browser.add_preload_script(&format!(
        "(send) => {{\n{IDLE_PROBE}\n\
         globalThis.__plumbProbe ??= {{\n\
           handlers: {{}},\n\
           call(command) {{ return this.handlers[command.type](command); }},\n\
         }};\n\
         __plumbIdle.startIdle(window, send, () => 1);\n}}"
    )))
    .await
    .unwrap();
    Some(browser)
}

async fn within<T>(f: impl std::future::Future<Output = T>) -> T {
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

/// Opens the page and waits for its probe's first idle.
async fn open(browser: &Browser, html: &'static str) {
    let url = serve(html).await;
    within(browser.navigate(&url)).await.unwrap();
    within(settle(browser, SettleFrom::Load, CEILING))
        .await
        .unwrap();
}

fn click(x: i64, y: i64) -> Value {
    json!([{
        "type": "pointer", "id": "plumb-mouse",
        "parameters": {"pointerType": "mouse"},
        "actions": [
            {"type": "pointerMove", "x": x, "y": y},
            {"type": "pointerDown", "button": 0},
            {"type": "pointerUp", "button": 0}
        ]
    }])
}

#[tokio::test]
async fn a_click_inside_a_frame_is_marked_and_settles() {
    let Some(browser) = launch().await else {
        return;
    };
    open(
        &browser,
        "<iframe style='position:fixed;left:0;top:0;width:400px;height:300px;border:0' \
         srcdoc=\"<button style='width:200px;height:100px'>Go</button>\"></iframe>",
    )
    .await;
    within(browser.perform_input(click(50, 50))).await.unwrap();
    within(settle(&browser, SettleFrom::Input { inputs: 1 }, CEILING))
        .await
        .unwrap();
    within(browser.close()).await.unwrap();
}

#[tokio::test]
async fn a_click_inside_a_cross_origin_frame_is_marked_and_settles() {
    let Some(browser) = launch().await else {
        return;
    };
    // The page is on 127.0.0.1 and the frame on localhost: another origin,
    // and in Chrome another process.
    let frame = serve("<button style='width:200px;height:100px'>Go</button>")
        .await
        .replace("127.0.0.1", "localhost");
    let page: &'static str = Box::leak(
        format!(
            "<iframe style='position:fixed;left:0;top:0;width:400px;height:300px;border:0' \
             src='{frame}'></iframe>"
        )
        .into_boxed_str(),
    );
    open(&browser, page).await;
    within(browser.perform_input(click(50, 50))).await.unwrap();
    within(settle(&browser, SettleFrom::Input { inputs: 1 }, CEILING))
        .await
        .unwrap();
    within(browser.close()).await.unwrap();
}

#[tokio::test]
async fn the_mark_command_lets_a_hover_settle() {
    let Some(browser) = launch().await else {
        return;
    };
    open(&browser, "<button>Hover me</button>").await;
    within(browser.perform_input(json!([{
        "type": "pointer", "id": "plumb-mouse",
        "parameters": {"pointerType": "mouse"},
        "actions": [{"type": "pointerMove", "x": 10, "y": 10}]
    }])))
    .await
    .unwrap();
    let reply = within(browser.probe_call(json!({"type": "mark"})))
        .await
        .unwrap();
    assert_eq!(reply, Value::Null);
    within(settle(&browser, SettleFrom::Input { inputs: 1 }, CEILING))
        .await
        .unwrap();
    within(browser.close()).await.unwrap();
}

/// A frame whose button tells the page when it is pressed, and finishes its
/// work 300ms after the click, then tells the page, which records both
/// where the probe can read them back.
const LATE_FRAME: &str = "<button style='width:200px;height:100px' \
     onpointerdown='parent.postMessage(\"clicked\", \"*\")' \
     onclick='setTimeout(() => parent.postMessage(\"done\", \"*\"), 300)'>Go</button>";

/// The page around a frame: `done` replies whether the frame has finished,
/// `clicked` whether its button was pressed at all.
fn page_with_frame(frame_attr: &str) -> &'static str {
    Box::leak(
        format!(
            "<script>\
               __plumbProbe.handlers.done = () => document.body.dataset.done === 'yes';\
               __plumbProbe.handlers.clicked = () => document.body.dataset.clicked === 'yes';\
               addEventListener('message', (e) => {{\
                 if (e.data === 'done') document.body.dataset.done = 'yes';\
                 if (e.data === 'clicked') document.body.dataset.clicked = 'yes';\
               }});\
             </script>\
             <iframe style='position:fixed;left:0;top:0;width:400px;height:300px;border:0' \
             {frame_attr}></iframe>"
        )
        .into_boxed_str(),
    )
}

#[tokio::test]
async fn work_a_click_starts_inside_a_frame_is_waited_for() {
    let Some(browser) = launch().await else {
        return;
    };
    let srcdoc = LATE_FRAME.replace('"', "&quot;");
    open(&browser, page_with_frame(&format!("srcdoc=\"{srcdoc}\""))).await;
    within(browser.perform_input(click(50, 50))).await.unwrap();
    within(settle(&browser, SettleFrom::Input { inputs: 1 }, CEILING))
        .await
        .unwrap();
    let done = within(browser.probe_call(json!({"type": "done"})))
        .await
        .unwrap();
    assert_eq!(done, json!(true), "settled before the frame's timer ran");
    within(browser.close()).await.unwrap();
}

#[tokio::test]
async fn work_a_click_starts_inside_a_cross_origin_frame_is_waited_for() {
    let Some(browser) = launch().await else {
        return;
    };
    // The page is on 127.0.0.1 and the frame on localhost: another origin,
    // and in Chrome another process.
    let frame = serve(LATE_FRAME).await.replace("127.0.0.1", "localhost");
    open(&browser, page_with_frame(&format!("src='{frame}'"))).await;
    within(browser.perform_input(click(50, 50))).await.unwrap();
    within(settle(&browser, SettleFrom::Input { inputs: 1 }, CEILING))
        .await
        .unwrap();
    match browser.kind() {
        BrowserKind::Chrome => {
            // Tell a click that never reached the frame (it landed on the
            // page, which marks it and has nothing to wait for) from one
            // the frame saw but settling did not wait for.
            let clicked = within(browser.probe_call(json!({"type": "clicked"})))
                .await
                .unwrap();
            let done = within(browser.probe_call(json!({"type": "done"})))
                .await
                .unwrap();
            assert_eq!(
                clicked,
                json!(true),
                "the click never reached the cross-origin frame's button"
            );
            assert_eq!(done, json!(true), "settled before the frame's timer ran");
        }
        // Firefox: input.performActions on the top context does not reach
        // a cross-origin (out-of-process) frame, so the frame never sees
        // the click and starts nothing to wait for. Plumb should route the
        // input to the frame's own context: issue #46.
        BrowserKind::Firefox => {
            let clicked = within(browser.probe_call(json!({"type": "clicked"})))
                .await
                .unwrap();
            assert_eq!(
                clicked,
                json!(false),
                "the click now reaches a cross-origin frame in Firefox (issue #46): \
                 expect the frame's work to be waited for, as in Chrome"
            );
        }
    }
    within(browser.close()).await.unwrap();
}

/// Opens a page around this frame and waits for its load to settle.
async fn opens_and_settles(frame_attr: &str) {
    let Some(browser) = launch().await else {
        return;
    };
    let page = page_with_frame(frame_attr);
    open(&browser, page).await;
    within(browser.close()).await.unwrap();
}

#[tokio::test]
async fn a_hidden_cross_origin_frame_does_not_keep_the_page_busy() {
    // Chrome runs no animation frames in a hidden cross-origin frame.
    let frame = serve("<p>Analytics</p>")
        .await
        .replace("127.0.0.1", "localhost");
    opens_and_settles(&format!("src='{frame}' hidden")).await;
}

#[tokio::test]
async fn a_frame_that_may_not_run_scripts_does_not_keep_the_page_busy() {
    // The probe starts in the frame, but the frame's own events never run.
    opens_and_settles("sandbox srcdoc='<p>Ad</p>'").await;
}
