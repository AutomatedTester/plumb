//! Headless Chromium, driven over WebDriver BiDi through chromedriver.
//!
//! [`Chromium::launch`] starts chromedriver, opens a BiDi-only session on its
//! `ws://…/session` endpoint (no WebDriver classic HTTP), and drives the
//! first top-level browsing context.
//!
//! # The probe contract, as the browser side sees it
//!
//! - [`BrowserSession::add_preload_script`] takes a JavaScript function
//!   declaration. It runs before any page script on every load and is
//!   called with one argument: a function that sends a message to the
//!   daemon on the `plumb.probe` BiDi channel ([`PROBE_CHANNEL`]). Each
//!   message is a plain object matching `ProbeMessage` in the protocol
//!   schema.
//! - [`BrowserSession::probe_call`] calls
//!   `globalThis.__plumbProbe.call(command)` in the page and returns what it
//!   returns (or resolves to), which must be JSON-serialisable.

use std::{
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

use async_trait::async_trait;
use base64::Engine as _;
use plumb_protocol::{
    protocol::ProbeMessage,
    tool::{ToolError, ToolResult},
};
use serde_json::{json, Map, Value};
use tokio::{
    io::{AsyncBufReadExt, BufReader},
    process::{Child, Command},
    sync::{broadcast, mpsc, Mutex},
    time::timeout,
};

use crate::{
    bidi::{BidiClient, BidiEvent},
    BrowserSession,
};

/// The BiDi channel the in-page probe sends on. Matches `CHANNEL` in
/// `probe/web`.
pub const PROBE_CHANNEL: &str = "plumb.probe";

/// Calls the probe's hook with a command passed as JSON text and returns
/// its reply as JSON text, so no value is cut short by BiDi's
/// serialisation depth.
const PROBE_CALL: &str =
    "(json) => Promise.resolve(globalThis.__plumbProbe.call(JSON.parse(json)))\
    .then((reply) => JSON.stringify(reply === undefined ? null : reply))";

/// Where to find chromedriver and Chrome, and how to start Chrome.
#[derive(Debug, Clone, PartialEq)]
pub struct LaunchOptions {
    /// The chromedriver binary. Its major version must match Chrome's.
    pub chromedriver: PathBuf,
    /// The Chrome binary. `None` lets chromedriver find it.
    pub chrome: Option<PathBuf>,
    /// Extra Chrome arguments, after `--headless=new`.
    pub args: Vec<String>,
}

impl LaunchOptions {
    /// Reads `PLUMB_CHROMEDRIVER` (default: `chromedriver` on `PATH`),
    /// `PLUMB_CHROME` and `PLUMB_CHROME_ARGS` (space separated). `None`
    /// when no chromedriver can be found.
    pub fn from_env() -> Option<Self> {
        let chromedriver = match std::env::var_os("PLUMB_CHROMEDRIVER") {
            Some(path) => PathBuf::from(path),
            None => on_path("chromedriver")?,
        };
        Some(Self {
            chromedriver,
            chrome: std::env::var_os("PLUMB_CHROME").map(PathBuf::from),
            args: std::env::var("PLUMB_CHROME_ARGS")
                .unwrap_or_default()
                .split_whitespace()
                .map(str::to_owned)
                .collect(),
        })
    }
}

impl LaunchOptions {
    /// Adds Plumb's Chrome settings to `session.new` capabilities: headless,
    /// the extra arguments, and Plumb's binary.
    pub(crate) fn apply(&self, capabilities: &mut Value) {
        if !capabilities.is_object() {
            *capabilities = json!({});
        }
        let in_first_match = capabilities["firstMatch"]
            .as_array()
            .is_some_and(|all| all.iter().any(|c| c.get("goog:chromeOptions").is_some()));
        if in_first_match {
            // chromedriver refuses a key in both alwaysMatch and firstMatch,
            // so extend each firstMatch entry instead.
            for entry in capabilities["firstMatch"]
                .as_array_mut()
                .into_iter()
                .flatten()
            {
                self.extend(entry);
            }
        } else {
            if !capabilities["alwaysMatch"].is_object() {
                capabilities["alwaysMatch"] = json!({});
            }
            self.extend(&mut capabilities["alwaysMatch"]);
        }
    }

    /// Adds Plumb's settings to one capabilities object's
    /// `goog:chromeOptions`. Chrome is always headless: the browser belongs
    /// to the daemon, not to a desktop.
    fn extend(&self, capabilities: &mut Value) {
        if !capabilities.is_object() {
            *capabilities = json!({});
        }
        let chrome = &mut capabilities["goog:chromeOptions"];
        if !chrome.is_object() {
            *chrome = json!({});
        }
        if !chrome["args"].is_array() {
            chrome["args"] = json!([]);
        }
        if let Some(args) = chrome["args"].as_array_mut() {
            args.push(json!("--headless=new"));
            args.extend(self.args.iter().map(|a| json!(a)));
        }
        // Plumb's configured Chrome wins: the browser belongs to the
        // daemon, and a client should not choose what program it runs.
        if let Some(binary) = &self.chrome {
            chrome["binary"] = json!(binary);
        }
    }
}

fn on_path(name: &str) -> Option<PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH")?)
        .map(|dir| dir.join(name))
        .find(|path| path.is_file())
}

/// A daemon-owned headless Chromium with one top-level browsing context.
/// Dropping it without [`Chromium::close`] kills Chrome and chromedriver.
///
/// Probe messages are buffered from launch, across navigations, until
/// [`BrowserSession::next_probe_message`] reads them. They are sorted from
/// the connection's other events as they arrive, so no amount of other
/// traffic (network, console) crowds them out.
#[derive(Debug)]
pub struct Chromium {
    bidi: BidiClient,
    context: String,
    probe: Mutex<mpsc::UnboundedReceiver<Result<Value, String>>>,
    // Field order matters: the browser is stopped before chromedriver.
    browser: BrowserGuard,
    driver: Child,
}

/// Stops Chrome when dropped, unless the session ended cleanly. Chrome
/// outlives a killed chromedriver, so it has to be stopped directly.
#[derive(Debug)]
pub(crate) struct BrowserGuard {
    pid: Option<u32>,
}

impl BrowserGuard {
    /// Guards the Chrome that a `session.new` result names.
    pub(crate) fn from_session(session: &Value) -> Self {
        Self {
            pid: session["capabilities"]["goog:processID"]
                .as_u64()
                .and_then(|pid| u32::try_from(pid).ok()),
        }
    }

    pub(crate) fn disarm(&mut self) {
        self.pid = None;
    }
}

impl Drop for BrowserGuard {
    fn drop(&mut self) {
        let Some(pid) = self.pid else { return };
        if !looks_like_chrome(pid) {
            return;
        }
        #[cfg(unix)]
        let _ = std::process::Command::new("kill")
            .arg(pid.to_string())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
}

/// Guards against killing an unrelated process that reused Chrome's pid
/// after Chrome died.
#[cfg(target_os = "linux")]
fn looks_like_chrome(pid: u32) -> bool {
    std::fs::read(format!("/proc/{pid}/cmdline"))
        .map(|cmdline| {
            let cmdline = String::from_utf8_lossy(&cmdline);
            cmdline.contains("chrom") && cmdline.contains("--test-type=webdriver")
        })
        .unwrap_or(false)
}

#[cfg(not(target_os = "linux"))]
fn looks_like_chrome(_pid: u32) -> bool {
    true
}

pub(crate) fn internal(what: impl std::fmt::Display) -> ToolError {
    ToolError::Internal(what.to_string())
}

impl Chromium {
    /// Starts chromedriver and Chrome and opens a BiDi session.
    pub async fn launch(options: &LaunchOptions) -> ToolResult<Self> {
        let (driver, port) = start_chromedriver(&options.chromedriver).await?;
        let bidi = BidiClient::connect(&format!("ws://127.0.0.1:{port}/session")).await?;
        let probe = Mutex::new(probe_messages(bidi.events()));

        let mut capabilities = json!({});
        options.apply(&mut capabilities);
        let session = bidi
            .command("session.new", json!({"capabilities": capabilities}))
            .await?;
        // From here on, a failure or a cancelled launch stops Chrome.
        let browser = BrowserGuard::from_session(&session);
        let tree = bidi
            .command("browsingContext.getTree", json!({"maxDepth": 0}))
            .await?;
        let context = tree["contexts"][0]["context"]
            .as_str()
            .ok_or_else(|| internal(format!("Chrome reported no browsing context: {tree}")))?
            .to_owned();
        bidi.command(
            "session.subscribe",
            json!({"events": ["script.message"], "contexts": [context]}),
        )
        .await?;
        Ok(Self {
            bidi,
            context,
            probe,
            browser,
            driver,
        })
    }

    /// The BiDi connection, for callers that need more than the trait.
    pub fn bidi(&self) -> &BidiClient {
        &self.bidi
    }

    /// Chrome's process id, as chromedriver reported it.
    pub fn browser_pid(&self) -> Option<u32> {
        self.browser.pid
    }

    /// The top-level browsing context this session drives.
    pub fn context(&self) -> &str {
        &self.context
    }

    /// Ends the BiDi session, which closes Chrome, then stops chromedriver.
    pub async fn close(mut self) -> ToolResult<()> {
        let ended = self.bidi.command("session.end", json!({})).await;
        if ended.is_ok() {
            self.browser.disarm();
        }
        let _ = self.driver.kill().await;
        ended.map(drop).map_err(Into::into)
    }
}

/// Sorts the probe's messages out of the connection's events, on a task of
/// its own that keeps up with the connection, into an unbounded queue.
fn probe_messages(
    mut events: broadcast::Receiver<BidiEvent>,
) -> mpsc::UnboundedReceiver<Result<Value, String>> {
    let (tx, rx) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        loop {
            let event = match events.recv().await {
                Ok(event) => event,
                Err(broadcast::error::RecvError::Lagged(n)) => {
                    let _ = tx.send(Err(format!("missed {n} browser events")));
                    continue;
                }
                Err(broadcast::error::RecvError::Closed) => return,
            };
            if event.method == "script.message" && event.params["channel"] == PROBE_CHANNEL {
                let data = remote_value_to_json(&event.params["data"]);
                if tx.send(Ok(data)).is_err() {
                    return;
                }
            }
        }
    });
    rx
}

/// How long chromedriver may take to say it is listening.
const DRIVER_STARTUP: Duration = Duration::from_secs(30);

/// Starts chromedriver on a free local port and waits until it says it is
/// listening. The port is picked by binding and releasing it, so another
/// process can take it first; chromedriver then exits and we try again.
pub(crate) async fn start_chromedriver(binary: &Path) -> ToolResult<(Child, u16)> {
    let mut failures = Vec::new();
    for _ in 0..3 {
        match timeout(DRIVER_STARTUP, try_start_chromedriver(binary)).await {
            Ok(Ok(started)) => return Ok(started),
            Ok(Err(e)) => failures.push(e.to_string()),
            Err(_) => {
                return Err(internal(format!(
                    "chromedriver did not start listening within {DRIVER_STARTUP:?}"
                )))
            }
        }
    }
    Err(internal(failures.join("\n")))
}

async fn try_start_chromedriver(binary: &Path) -> ToolResult<(Child, u16)> {
    let port = {
        let probe = std::net::TcpListener::bind("127.0.0.1:0").map_err(internal)?;
        probe.local_addr().map_err(internal)?.port()
    };
    let mut driver = Command::new(binary)
        .arg(format!("--port={port}"))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| internal(format!("cannot start {}: {e}", binary.display())))?;
    let stdout = driver.stdout.take().expect("stdout is piped");
    let mut lines = BufReader::new(stdout).lines();
    let mut said = String::new();
    loop {
        match lines.next_line().await {
            Ok(Some(line)) if line.contains("started successfully") => break,
            Ok(Some(line)) => {
                said.push_str(&line);
                said.push('\n');
            }
            _ => {
                return Err(internal(format!(
                    "chromedriver exited before listening on port {port}:\n{said}"
                )))
            }
        }
    }
    // Keep draining so chromedriver never blocks on a full pipe.
    tokio::spawn(async move { while let Ok(Some(_)) = lines.next_line().await {} });
    Ok((driver, port))
}

#[async_trait]
impl BrowserSession for Chromium {
    /// Waits until the new document is interactive (DOMContentLoaded).
    /// Settling beyond that is the probe's job.
    async fn navigate(&self, url: &str) -> ToolResult<()> {
        self.bidi
            .command(
                "browsingContext.navigate",
                json!({"context": self.context, "url": url, "wait": "interactive"}),
            )
            .await?;
        Ok(())
    }

    async fn add_preload_script(&self, source: &str) -> ToolResult<String> {
        let result = self
            .bidi
            .command(
                "script.addPreloadScript",
                json!({
                    "functionDeclaration": source,
                    "arguments": [{"type": "channel", "value": {
                        "channel": PROBE_CHANNEL,
                        "serializationOptions": {"maxObjectDepth": null},
                    }}],
                    "contexts": [self.context],
                }),
            )
            .await?;
        result["script"]
            .as_str()
            .map(str::to_owned)
            .ok_or_else(|| internal(format!("addPreloadScript returned no script id: {result}")))
    }

    async fn probe_call(&self, command: Value) -> ToolResult<Value> {
        let result = self
            .bidi
            .command(
                "script.callFunction",
                json!({
                    "functionDeclaration": PROBE_CALL,
                    "arguments": [{"type": "string", "value": command.to_string()}],
                    "target": {"context": self.context},
                    "awaitPromise": true,
                }),
            )
            .await?;
        if result["type"] == "exception" {
            return Err(internal(format!(
                "the probe threw: {}",
                result["exceptionDetails"]["text"]
                    .as_str()
                    .unwrap_or("unknown exception")
            )));
        }
        let text = result["result"]["value"]
            .as_str()
            .ok_or_else(|| internal(format!("the probe's reply is not JSON text: {result}")))?;
        serde_json::from_str(text).map_err(|e| internal(format!("the probe's reply: {e}")))
    }

    /// Cancel-safe: an unread message stays queued if the caller gives up.
    async fn next_probe_message(&self) -> ToolResult<ProbeMessage> {
        let data = match self.probe.lock().await.recv().await {
            Some(Ok(data)) => data,
            Some(Err(e)) => return Err(internal(e)),
            None => return Err(internal("the browser connection closed")),
        };
        serde_json::from_value(data.clone())
            .map_err(|e| internal(format!("bad probe message {data}: {e}")))
    }

    async fn perform_input(&self, actions: Value) -> ToolResult<()> {
        self.bidi
            .command(
                "input.performActions",
                json!({"context": self.context, "actions": actions}),
            )
            .await?;
        Ok(())
    }

    async fn capture_frame(&self) -> ToolResult<Vec<u8>> {
        let result = self
            .bidi
            .command(
                "browsingContext.captureScreenshot",
                json!({"context": self.context}),
            )
            .await?;
        let data = result["data"]
            .as_str()
            .ok_or_else(|| internal("captureScreenshot returned no data"))?;
        base64::engine::general_purpose::STANDARD
            .decode(data)
            .map_err(|e| internal(format!("screenshot is not base64: {e}")))
    }
}

/// Turns a BiDi `RemoteValue` back into plain JSON. Values JSON cannot hold
/// (`undefined`, `NaN`, functions, nodes and so on) become `null`, except
/// that an object field holding `undefined` is left out, as in
/// `JSON.stringify`.
pub fn remote_value_to_json(value: &Value) -> Value {
    let inner = &value["value"];
    match value["type"].as_str().unwrap_or_default() {
        "string" | "boolean" | "date" => inner.clone(),
        "number" => match inner {
            Value::Number(_) => inner.clone(),
            Value::String(s) if s == "-0" => json!(0),
            _ => Value::Null,
        },
        "bigint" => inner
            .as_str()
            .and_then(|s| s.parse::<i64>().ok())
            .map_or_else(|| inner.clone(), Value::from),
        "array" | "set" => Value::Array(
            inner
                .as_array()
                .map(|items| items.iter().map(remote_value_to_json).collect())
                .unwrap_or_default(),
        ),
        "object" | "map" => {
            let mut object = Map::new();
            for pair in inner.as_array().into_iter().flatten() {
                let key = match &pair[0] {
                    Value::String(key) => key.clone(),
                    remote => match remote_value_to_json(remote) {
                        Value::String(key) => key,
                        other => other.to_string(),
                    },
                };
                if pair[1]["type"] != "undefined" {
                    object.insert(key, remote_value_to_json(&pair[1]));
                }
            }
            Value::Object(object)
        }
        _ => Value::Null,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn options() -> LaunchOptions {
        LaunchOptions {
            chromedriver: "chromedriver".into(),
            chrome: Some("/opt/chrome".into()),
            args: vec!["--no-sandbox".into()],
        }
    }

    #[test]
    fn plumb_settings_join_the_callers_chrome_options() {
        let mut caps = json!({"alwaysMatch": {"goog:chromeOptions": {"args": ["--lang=fr"]}}});
        options().apply(&mut caps);
        assert_eq!(
            caps,
            json!({"alwaysMatch": {"goog:chromeOptions": {
                "args": ["--lang=fr", "--headless=new", "--no-sandbox"],
                "binary": "/opt/chrome"
            }}})
        );
    }

    #[test]
    fn chrome_options_in_first_match_are_extended_there_not_duplicated() {
        let mut caps = json!({"firstMatch": [
            {"goog:chromeOptions": {"binary": "/mine"}},
            {"browserName": "chrome"}
        ]});
        options().apply(&mut caps);
        assert_eq!(
            caps["alwaysMatch"].get("goog:chromeOptions"),
            None,
            "{caps}"
        );
        assert_eq!(
            caps["firstMatch"][0]["goog:chromeOptions"],
            json!({"binary": "/opt/chrome", "args": ["--headless=new", "--no-sandbox"]}),
            "Plumb's configured Chrome wins over a client's binary"
        );
        assert_eq!(
            caps["firstMatch"][1]["goog:chromeOptions"],
            json!({"binary": "/opt/chrome", "args": ["--headless=new", "--no-sandbox"]})
        );
    }

    #[test]
    fn capabilities_that_are_not_an_object_are_replaced() {
        let mut caps = json!("nonsense");
        options().apply(&mut caps);
        assert!(caps["alwaysMatch"]["goog:chromeOptions"]["args"].is_array());
    }

    #[test]
    fn remote_values_become_plain_json() {
        let remote = json!({
            "type": "object",
            "value": [
                ["type", {"type": "string", "value": "busy"}],
                ["reasons", {"type": "array", "value": [
                    {"type": "string", "value": "fetch"},
                    {"type": "number", "value": 2},
                    {"type": "boolean", "value": true},
                    {"type": "null"},
                    {"type": "undefined"},
                ]}],
            ]
        });
        assert_eq!(
            remote_value_to_json(&remote),
            json!({"type": "busy", "reasons": ["fetch", 2, true, null, null]})
        );
    }

    #[test]
    fn special_numbers_and_unserialisable_values_become_null() {
        for remote in [
            json!({"type": "number", "value": "NaN"}),
            json!({"type": "number", "value": "-0"}),
            json!({"type": "function"}),
            json!({"type": "node", "sharedId": "x"}),
        ] {
            let plain = remote_value_to_json(&remote);
            assert!(
                plain.is_null() || plain == json!(0),
                "{remote} gave {plain}"
            );
        }
    }

    #[test]
    fn undefined_object_fields_are_left_out() {
        let remote = json!({"type": "object", "value": [
            ["kept", {"type": "number", "value": 1}],
            ["gone", {"type": "undefined"}],
        ]});
        assert_eq!(remote_value_to_json(&remote), json!({"kept": 1}));
    }

    #[test]
    fn a_map_with_string_keys_becomes_an_object() {
        let remote = json!({"type": "map", "value": [["a", {"type": "number", "value": 1}]]});
        assert_eq!(remote_value_to_json(&remote), json!({"a": 1}));
    }
}
