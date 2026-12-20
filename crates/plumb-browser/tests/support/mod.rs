//! Test doubles and helpers shared by the integration tests.
#![allow(dead_code)] // Each test crate uses a different subset.

use std::{future::Future, sync::Mutex, time::Duration};

use std::sync::Arc;

use plumb_browser::{
    chromium::{Chromium, LaunchOptions},
    endpoint::{Endpoint, Timelines},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    time::timeout,
};

use plumb_protocol::{
    timeline::{RunOutcome, Stream},
    tool::{ToolError, ToolResult},
};
use plumb_timeline::{Hash, TimelineWriter};
use serde_json::Value;

/// Launches Chrome for a browser test.
///
/// Browser tests need chromedriver and a Chrome of the same major version
/// (see `LaunchOptions::from_env`). Without them a test says so and passes,
/// unless `PLUMB_REQUIRE_BROWSER` is set, as it is in CI, where a missing
/// browser fails the run.
pub async fn launch() -> Option<Chromium> {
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

pub async fn within<T>(f: impl Future<Output = T>) -> T {
    timeout(Duration::from_secs(60), f)
        .await
        .expect("timed out")
}

/// Serves `html` for every request and returns the server's URL.
pub async fn serve(html: &'static str) -> String {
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

/// Starts a BiDi endpoint whose sessions all record into one fake timeline.
pub async fn endpoint() -> Option<(Endpoint, Arc<FakeTimeline>)> {
    let Some(options) = LaunchOptions::from_env() else {
        assert!(
            std::env::var_os("PLUMB_REQUIRE_BROWSER").is_none(),
            "PLUMB_REQUIRE_BROWSER is set but no chromedriver was found"
        );
        eprintln!("skipped: no chromedriver (set PLUMB_CHROMEDRIVER)");
        return None;
    };
    let timeline = Arc::new(FakeTimeline::default());
    let shared = timeline.clone();
    let timelines: Timelines = Arc::new(move || Ok(shared.clone() as Arc<dyn TimelineWriter>));
    let endpoint = Endpoint::bind("127.0.0.1:0", options, timelines)
        .await
        .unwrap();
    Some((endpoint, timeline))
}

/// One appended event, as the fake timeline saw it.
#[derive(Debug, Clone, PartialEq)]
pub struct Appended {
    pub stream: Stream,
    pub cause: Option<String>,
    pub body: Value,
}

/// An in-memory timeline writer. Blobs are named by their length and
/// position, which is enough to tell them apart in tests.
#[derive(Debug, Default)]
pub struct FakeTimeline {
    pub events: Mutex<Vec<Appended>>,
    pub blobs: Mutex<Vec<Vec<u8>>>,
    pub nondeterminism: Mutex<Vec<String>>,
    /// When set, every append fails with this message.
    pub fail_with: Mutex<Option<String>>,
}

impl FakeTimeline {
    pub fn events(&self) -> Vec<Appended> {
        self.events.lock().unwrap().clone()
    }
}

impl TimelineWriter for FakeTimeline {
    fn run(&self) -> &str {
        "fake-run"
    }
    fn append(&self, stream: Stream, cause: Option<&str>, body: Value) -> ToolResult<u64> {
        if let Some(message) = self.fail_with.lock().unwrap().clone() {
            return Err(ToolError::Internal(message));
        }
        let mut events = self.events.lock().unwrap();
        events.push(Appended {
            stream,
            cause: cause.map(str::to_owned),
            body,
        });
        Ok(events.len() as u64 - 1)
    }
    fn put_blob(&self, bytes: &[u8]) -> ToolResult<Hash> {
        let mut blobs = self.blobs.lock().unwrap();
        blobs.push(bytes.to_vec());
        Ok(Hash(format!("sha256:{:064x}", blobs.len())))
    }
    fn declare_nondeterminism(&self, what: &str) -> ToolResult<()> {
        self.nondeterminism.lock().unwrap().push(what.to_owned());
        Ok(())
    }
    fn finish(&self, _: RunOutcome) -> ToolResult<()> {
        Ok(())
    }
}
