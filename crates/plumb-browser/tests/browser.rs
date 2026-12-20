//! The browser session against a real headless browser (Chrome or Firefox).
//!
//! These need a browser; see `support::launch`.

mod support;

use std::time::Duration;

use plumb_browser::BrowserSession;
use plumb_protocol::{
    protocol::{LogLevel, ProbeMessage},
    tool::ToolError,
};
use serde_json::json;
use support::{launch, serve, within};
use tokio::net::TcpListener;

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
async fn dropping_the_session_without_closing_still_stops_the_browser() {
    let Some(browser) = launch().await else {
        return;
    };
    let pid = browser
        .browser_pid()
        .expect("the session reports the browser's pid");
    drop(browser);
    // The browser exits asynchronously; bound the wait rather than sleep.
    within(async {
        while is_running(pid) {
            tokio::task::yield_now().await;
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await;
}

#[tokio::test]
async fn closing_the_browser_removes_its_profile() {
    let Some(browser) = launch().await else {
        return;
    };
    let profile = browser
        .profile_dir()
        .expect("the browser has a profile directory")
        .to_owned();
    assert!(profile.exists());
    within(browser.close()).await.unwrap();
    assert!(!profile.exists(), "{}", profile.display());
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn dropping_the_browser_removes_its_profile_once_it_exits() {
    let Some(browser) = launch().await else {
        return;
    };
    let profile = browser
        .profile_dir()
        .expect("the browser has a profile directory")
        .to_owned();
    drop(browser);
    wait_until_removed(&profile).await;
}

/// Waits for a dropped browser's profile to be removed, which a thread
/// does once the browser has exited. If it is still there after 30s, fails
/// with what is left in it and which processes still name it.
#[cfg(target_os = "linux")]
async fn wait_until_removed(profile: &std::path::Path) {
    for _ in 0..600 {
        if !profile.exists() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let left: Vec<_> = std::fs::read_dir(profile)
        .map(|dir| dir.flatten().map(|e| e.path()).collect())
        .unwrap_or_default();
    let mut holders = Vec::new();
    for entry in std::fs::read_dir("/proc").unwrap().flatten() {
        let Ok(cmdline) = std::fs::read(entry.path().join("cmdline")) else {
            continue;
        };
        let cmdline = String::from_utf8_lossy(&cmdline).replace('\0', " ");
        if cmdline.contains(&*profile.to_string_lossy()) {
            let stat = std::fs::read_to_string(entry.path().join("stat")).unwrap_or_default();
            holders.push(format!("{stat:.60} :: {cmdline:.300}"));
        }
    }
    panic!(
        "the profile is still there after 30s: {}\nleft: {left:#?}\nprocesses naming it: {holders:#?}",
        profile.display()
    );
}

/// Kills the browser outright, as a crash would, and waits until it is gone.
#[cfg(target_os = "linux")]
async fn crash(browser: &plumb_browser::browser::Browser) {
    let pid = browser
        .browser_pid()
        .expect("the session reports the browser's pid");
    let killed = std::process::Command::new("kill")
        .args(["-KILL", &pid.to_string()])
        .status()
        .unwrap();
    assert!(killed.success());
    within(async {
        while is_running(pid) {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await;
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn closing_a_crashed_browser_removes_its_profile() {
    let Some(browser) = launch().await else {
        return;
    };
    let profile = browser
        .profile_dir()
        .expect("the browser has a profile directory")
        .to_owned();
    crash(&browser).await;
    // Firefox's BiDi connection is gone, so closing fails there; chromedriver
    // still ends the session. Either way the profile goes.
    let _ = within(browser.close()).await;
    assert!(!profile.exists(), "{}", profile.display());
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn dropping_a_crashed_browser_removes_its_profile() {
    let Some(browser) = launch().await else {
        return;
    };
    let profile = browser
        .profile_dir()
        .expect("the browser has a profile directory")
        .to_owned();
    crash(&browser).await;
    drop(browser);
    wait_until_removed(&profile).await;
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

#[tokio::test]
async fn probe_messages_survive_a_flood_of_other_browser_events() {
    let Some(browser) = launch().await else {
        return;
    };
    // A recorder listens to console output on the same connection; a page
    // that logs a lot must not crowd out the probe's messages.
    within(browser.bidi().command(
        "session.subscribe",
        json!({"events": ["log.entryAdded"], "contexts": [browser.context()]}),
    ))
    .await
    .unwrap();
    within(browser.add_preload_script(
        "(send) => send({type: 'log', level: 'info', text: 'before the flood'})",
    ))
    .await
    .unwrap();
    let url = serve("<script>for (let i = 0; i < 20000; i++) console.log(i)</script>").await;
    within(browser.navigate(&url)).await.unwrap();
    // BiDi keeps order on a connection: this reply comes after every
    // console event the page's script raised.
    within(browser.bidi().command(
        "script.evaluate",
        json!({"expression": "1", "target": {"context": browser.context()}, "awaitPromise": false}),
    ))
    .await
    .unwrap();
    let message = within(browser.next_probe_message()).await.unwrap();
    assert_eq!(
        message,
        ProbeMessage::Log {
            level: LogLevel::Info,
            text: "before the flood".into()
        }
    );
    within(browser.close()).await.unwrap();
}
