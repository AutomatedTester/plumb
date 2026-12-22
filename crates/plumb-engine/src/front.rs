//! A page in front of a slice (`spec/services.md`): the two settle as one
//! and run on one clock.
//!
//! A page is busy while a request of its waits for an answer. When the
//! service it asked waits for the virtual clock, no answer comes until the
//! clock moves, so the page has settled as far as it can: [`Front`] tells
//! the settle it is idle then. The probe goes on saying what it waits for,
//! so the next settle finds out the same way.

use std::sync::{Arc, Mutex};

use plumb_act::{ActResult, Beside};
use plumb_browser::BrowserSession;
use plumb_protocol::{protocol::ProbeMessage, tool::ToolResult};
use plumb_world::network::Holder;
use serde_json::Value;

use crate::slice::{self, Standing};

/// A session's page, with the slice it is in front of.
pub(crate) struct Front<'a> {
    page: &'a dyn BrowserSession,
    slice: Arc<slice::Live>,
    holder: Holder,
    seen: Mutex<Seen>,
}

/// What the page's probe said last.
#[derive(Default)]
struct Seen {
    /// Why it is busy; empty when it is not.
    reasons: Vec<String>,
    /// The latest version of its tree.
    version: u64,
}

impl<'a> Front<'a> {
    pub(crate) fn new(
        page: &'a dyn BrowserSession,
        slice: Arc<slice::Live>,
        holder: Holder,
    ) -> Front<'a> {
        Front {
            page,
            slice,
            holder,
            seen: Mutex::default(),
        }
    }

    fn note(&self, message: &ProbeMessage) {
        let mut seen = self.seen.lock().expect("seen lock");
        match message {
            ProbeMessage::Busy { reasons } => seen.reasons.clone_from(reasons),
            ProbeMessage::Idle { version } => {
                seen.reasons.clear();
                seen.version = *version;
            }
            ProbeMessage::Version { version } => seen.version = *version,
            ProbeMessage::TreeDiff { diff } => seen.version = diff.to_version,
            ProbeMessage::Log { .. } | ProbeMessage::ClockEscaped { .. } => {}
        }
    }

    /// Ends once all the page waits for is answers that wait for the clock
    /// (or that a declared poll waits for), and never otherwise. Gives its
    /// tree's version.
    async fn waits(&self) -> u64 {
        let gate = self.slice.gate();
        let mut changes = gate.changes();
        loop {
            changes.borrow_and_update();
            let waiting = {
                let seen = self.seen.lock().expect("seen lock");
                let all = seen.reasons.iter().all(|r| is_request(r));
                seen.reasons.len() * usize::from(all)
            };
            // One the slice has no part in is the page's own to wait for.
            if waiting > 0 && self.slice.asked_by_page() > 0 && self.slice.settle().await.is_ok() {
                // What was asked after them has its answer: the page may go
                // on with that, and say so.
                self.holder.let_by().await;
                if changes.has_changed().unwrap_or(false) {
                    continue;
                }
                let settled = !matches!(self.slice.standing(), Standing::Busy(_));
                if settled && self.slice.asked_by_page() == waiting {
                    return self.seen.lock().expect("seen lock").version;
                }
            }
            if changes.changed().await.is_err() {
                std::future::pending::<()>().await;
            }
        }
    }
}

/// Whether a busy reason is a request that waits for its response
/// (`probe/web/src/idle.ts`), in the page or in a frame.
fn is_request(reason: &str) -> bool {
    let reason = reason.trim_start_matches("frame ");
    reason.starts_with("fetch ") || reason.starts_with("xhr ")
}

#[async_trait::async_trait]
impl BrowserSession for Front<'_> {
    async fn navigate(&self, url: &str) -> ToolResult<()> {
        self.page.navigate(url).await
    }
    async fn add_preload_script(&self, source: &str) -> ToolResult<String> {
        self.page.add_preload_script(source).await
    }
    /// A page told to move its clock has the time its services have: what
    /// they answered on the way there may reach it.
    async fn probe_call(&self, command: Value) -> ToolResult<Value> {
        let moves = command["type"] == "clock.advance";
        let reply = self.page.probe_call(command).await;
        if moves {
            self.holder.resume_responses();
        }
        reply
    }
    async fn remove_preload_script(&self, id: &str) -> ToolResult<()> {
        self.page.remove_preload_script(id).await
    }
    async fn probe_call_documents(&self, command: Value) -> ToolResult<Vec<ToolResult<Value>>> {
        self.page.probe_call_documents(command).await
    }
    async fn probe_call_frames(&self, command: Value) -> ToolResult<Vec<ToolResult<Value>>> {
        self.page.probe_call_frames(command).await
    }
    async fn next_probe_message(&self) -> ToolResult<ProbeMessage> {
        tokio::select! {
            biased;
            message = self.page.next_probe_message() => {
                let message = message?;
                self.note(&message);
                Ok(message)
            }
            version = self.waits() => Ok(ProbeMessage::Idle { version }),
        }
    }
    async fn perform_input(&self, actions: Value) -> ToolResult<()> {
        self.page.perform_input(actions).await
    }
    async fn capture_frame(&self) -> ToolResult<Vec<u8>> {
        self.page.capture_frame().await
    }
}

/// The slice, as an advance of the page's clock moves it along.
#[async_trait::async_trait]
impl Beside for Front<'_> {
    async fn settle(&self) -> ActResult<()> {
        self.slice.settle().await
    }
    async fn timers(&self) -> ActResult<(u64, Option<f64>)> {
        self.slice.timers().await
    }
    /// The page is still at the time before, so it hears no answer until it
    /// has moved too.
    async fn step_to(&self, to_ms: f64) -> ActResult<u64> {
        self.holder.hold_responses(true).await;
        self.slice.step_to(to_ms).await
    }
}

impl Drop for Front<'_> {
    /// Whatever became of the advance, the page hears its answers again.
    fn drop(&mut self) {
        self.holder.resume_responses();
    }
}
