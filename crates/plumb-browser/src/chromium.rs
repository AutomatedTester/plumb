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

use std::path::PathBuf;

use async_trait::async_trait;
use plumb_protocol::{
    protocol::ProbeMessage,
    tool::{ToolError, ToolResult},
};
use serde_json::Value;

use crate::{bidi::BidiClient, BrowserSession};

/// The BiDi channel the in-page probe sends on. Matches `CHANNEL` in
/// `probe/web`.
pub const PROBE_CHANNEL: &str = "plumb.probe";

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
        None
    }
}

/// A daemon-owned headless Chromium with one top-level browsing context.
#[derive(Debug)]
pub struct Chromium {
    _private: (),
}

impl Chromium {
    /// Starts chromedriver and Chrome and opens a BiDi session.
    pub async fn launch(_options: &LaunchOptions) -> ToolResult<Self> {
        Err(ToolError::NotImplemented("browser launch"))
    }

    /// The BiDi connection, for callers that need more than the trait.
    pub fn bidi(&self) -> &BidiClient {
        unimplemented!()
    }

    /// The top-level browsing context this session drives.
    pub fn context(&self) -> &str {
        ""
    }

    /// Ends the BiDi session, which closes Chrome, then stops chromedriver.
    pub async fn close(self) -> ToolResult<()> {
        Err(ToolError::NotImplemented("browser close"))
    }
}

#[async_trait]
impl BrowserSession for Chromium {
    async fn navigate(&self, _url: &str) -> ToolResult<()> {
        Err(ToolError::NotImplemented("navigate"))
    }
    async fn add_preload_script(&self, _source: &str) -> ToolResult<String> {
        Err(ToolError::NotImplemented("add_preload_script"))
    }
    async fn probe_call(&self, _command: Value) -> ToolResult<Value> {
        Err(ToolError::NotImplemented("probe_call"))
    }
    async fn next_probe_message(&self) -> ToolResult<ProbeMessage> {
        Err(ToolError::NotImplemented("next_probe_message"))
    }
    async fn perform_input(&self, _actions: Value) -> ToolResult<()> {
        Err(ToolError::NotImplemented("perform_input"))
    }
    async fn capture_frame(&self) -> ToolResult<Vec<u8>> {
        Err(ToolError::NotImplemented("capture_frame"))
    }
}

/// Turns a BiDi `RemoteValue` back into plain JSON. Values JSON cannot hold
/// (`undefined`, functions, nodes and so on) become `null`.
pub fn remote_value_to_json(_value: &Value) -> Value {
    Value::Null
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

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
    fn a_map_with_string_keys_becomes_an_object() {
        let remote = json!({"type": "map", "value": [["a", {"type": "number", "value": 1}]]});
        assert_eq!(remote_value_to_json(&remote), json!({"a": 1}));
    }
}
