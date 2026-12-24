//! A warm browser that hangs while it is idle (Chrome, or Firefox with
//! `SPUL_BROWSER=firefox`) does not take the next session with it.
//!
//! It stops every process this one started, so this file has one test.
//!
//! It needs that browser (see `LaunchOptions::try_from_env`). Without it the
//! test says so and passes, unless `SPUL_REQUIRE_BROWSER` is set, as it is in
//! CI.
#![cfg(unix)]

use std::{process::Command, time::Duration};

use serde_json::json;
use spul_browser::{browser::LaunchOptions, counts::made_ahead};
use spul_build::driver::Driver;
use spul_daemon::{Daemon, Dispatch};
use spul_engine::Wired;
use spul_protocol::protocol::Method;

/// Sends `signal` to the browser or driver this process started.
fn signal(signal: &str, children: &[String]) {
    let sent = Command::new("kill").arg(signal).args(children).status();
    assert!(sent.unwrap().success());
}

#[tokio::test]
async fn a_browser_that_hangs_while_idle_is_given_up_for_a_fresh_one() {
    let options = match LaunchOptions::try_from_env() {
        Ok(options) => options,
        Err(why) => {
            let required = std::env::var_os("SPUL_REQUIRE_BROWSER").is_some();
            assert!(!required, "SPUL_REQUIRE_BROWSER is set but {why}");
            eprintln!("skipped: {why}");
            return;
        }
    };
    let dir = tempfile::tempdir().unwrap();
    let engine = Wired::new(Driver::new(dir.path()), dir.path().join("timelines"))
        .unwrap()
        .with_browser(Some(options))
        .keeping_browsers_warm();
    let launches = engine.launches();
    let daemon = Daemon::new(engine);

    let new = daemon.call(Method::SessionNew, json!({})).await.unwrap();
    let ended = json!({"session": new["session"]});
    daemon.call(Method::SessionEnd, ended).await.unwrap();
    // Its next tab is open once nothing more is asked of it.
    let mut asked = 0;
    while made_ahead() == 0 || made_ahead() != asked {
        asked = made_ahead();
        tokio::time::sleep(Duration::from_millis(1000)).await;
    }

    let me = std::process::id().to_string();
    let children = Command::new("pgrep").args(["-P", &me]).output().unwrap();
    let children = String::from_utf8(children.stdout).unwrap();
    let children: Vec<String> = children.lines().map(str::to_owned).collect();
    signal("-STOP", &children);
    let next = daemon.call(Method::SessionNew, json!({})).await;
    signal("-CONT", &children);

    let next = next.unwrap();
    assert_eq!(launches.count(), 2);
    let ended = json!({"session": next["session"]});
    daemon.call(Method::SessionEnd, ended).await.unwrap();
    daemon.shutdown().await;
}
