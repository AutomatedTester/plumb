//! The gated network on a real browser, over WebDriver BiDi.
//!
//! An [`Interceptor`] adds a `network.addIntercept` at `beforeRequestSent`
//! for the whole session (pages, workers and service workers alike) and
//! answers each blocked request as its test's [`Gate`] decides:
//!
//! | Decision | BiDi command |
//! | --- | --- |
//! | fixture, tape entry | `network.provideResponse` with the canned response |
//! | pass-through, record | `network.continueRequest` |
//! | refused, or a tool error | `network.failRequest` |
//!
//! In record mode a `network.addDataCollector` keeps response bodies, and
//! each recorded exchange is written once its `network.responseCompleted`
//! arrives. An open world (`network = "open"`) intercepts nothing.
//!
//! The interceptor reports what answered each request ([`Handled`]) and
//! the tape it recorded ([`Report`]); writing them to the timeline and to
//! disk is the engine's job.

use std::{path::PathBuf, sync::Arc};

use plumb_browser::{bidi::BidiClient, browser::Browser};
use plumb_protocol::{
    timeline::AnsweredBy,
    tool::{ToolError, ToolResult},
    world::{Tape, TapeEntry, World},
};

use crate::gate::Mode;
/// The largest response body record mode keeps, in bytes.
pub const MAX_RECORDED_BODY: u64 = 16 * 1024 * 1024;

/// Anything that owns a BiDi connection the interceptor can use.
pub trait HasBidi: Send + Sync + 'static {
    fn bidi(&self) -> &BidiClient;
}

impl HasBidi for Browser {
    fn bidi(&self) -> &BidiClient {
        Browser::bidi(self)
    }
}

impl HasBidi for BidiClient {
    fn bidi(&self) -> &BidiClient {
        self
    }
}

/// What one test's gated network needs.
#[derive(Debug, Clone)]
pub struct Options {
    /// The test's world, after overrides (see [`crate::overrides::for_test`]).
    pub world: World,
    pub mode: Mode,
    /// In replay, the test's tape, if it has one.
    pub tape: Option<Tape>,
    /// The tape's path from the repository root, as events name it.
    pub tape_path: Option<String>,
    /// The directory of `plumb.toml`, which fixture `file`s are relative to.
    pub root: PathBuf,
    /// The top-level browsing contexts to gate; `None` gates the whole
    /// session, workers included.
    pub contexts: Option<Vec<String>>,
}

/// How one request was answered.
#[derive(Debug, Clone, PartialEq)]
pub enum Verdict {
    /// Answered. `None` in record mode, where the real network answered a
    /// request that goes on the tape.
    Answered(Option<AnsweredBy>),
    /// Nothing declared answers it: the test fails with its name.
    Refused,
    /// The browser's own request for `/favicon.ico`, which no page asked
    /// for and nothing declared answers: answered 404, never taped and
    /// never refused. Firefox makes it; Chrome headless does not.
    BrowserFavicon,
    /// The world could not decide (such as a fixture tie, or a fixture file
    /// that cannot be read): a tool error, never a pass or a fail.
    ToolError(String),
}

/// One request the interceptor saw, in the order they arrived.
#[derive(Debug, Clone, PartialEq)]
pub struct Handled {
    /// The BiDi request id, the same on each of its redirects.
    pub request: String,
    pub redirect_count: u64,
    pub method: String,
    pub url: String,
    pub verdict: Verdict,
    /// True when it matched a declared poll.
    pub periodic: bool,
}

/// What the interceptor did, once stopped.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Report {
    pub handled: Vec<Handled>,
    /// In record mode, the exchanges in the order their requests were sent.
    pub recorded: Vec<TapeEntry>,
    /// In record mode, requests sent to the real network whose response
    /// never completed (such as an open event stream), by method and URL.
    pub incomplete: Vec<(String, String)>,
    /// Plumb's own failures while gating: a request the world could not
    /// decide, a command the browser rejected, a lost connection. Any one
    /// makes the test a tool error, never a pass or a fail.
    pub tool_errors: Vec<String>,
}

/// Gates one test's network until [`Interceptor::stop`].
pub struct Interceptor;

impl Interceptor {
    /// Starts gating.
    pub async fn start<B: HasBidi>(owner: Arc<B>, options: Options) -> ToolResult<Self> {
        let _ = (owner, options);
        Err(ToolError::NotImplemented("network interception"))
    }

    /// The requests refused so far, by method and URL.
    pub fn refused(&self) -> Vec<(String, String)> {
        Vec::new()
    }

    /// Every request handled so far.
    pub fn handled(&self) -> Vec<Handled> {
        Vec::new()
    }

    /// Stops gating and reports what happened.
    pub async fn stop(self) -> Report {
        Report::default()
    }
}
