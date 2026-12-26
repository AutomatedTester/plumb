//! One step in the browser's history, and which document hears of it.
//!
//! The browser answers `browsingContext.traverseHistory` before the page
//! has got anywhere: Chrome as it sets off, Firefox once it has arrived, or
//! after a second. Both have said by then, in a `navigationStarted` event,
//! whether another page is coming, in the tab or in a frame of it, and a
//! step within the page has been handed to the page. So:
//!
//! - no page is coming: the page that is there is marked at once;
//! - one is coming in the tab: its own `load` marks it, or, if it never
//!   comes, the page that stays is marked then;
//! - one is coming in a frame: the page around it is marked once the frame
//!   shows it. A frame of another site says nothing until then.

use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::{json, Value};
use tokio::sync::{mpsc, Mutex};

use crate::{
    bidi::{BidiClient, BidiError, BidiEvent},
    browser::{BrowserKind, REALM_CREATED},
    leaving,
};

/// A direction in the history.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HistoryStep {
    Back,
    Forward,
}

impl HistoryStep {
    fn delta(self) -> i32 {
        match self {
            HistoryStep::Back => -1,
            HistoryStep::Forward => 1,
        }
    }
}

/// What a [`HistoryStep`] came to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Traversed {
    /// The step was there. The app may still have refused it.
    Went,
    /// There was no such step, and nothing happened.
    NoStep,
    /// The step led to what the tab showed before the app, so the app had
    /// none. Once that has settled, a step forward leads back to the app,
    /// whose page may load again.
    BeforeTheApp,
}

/// Whether the page is the app's first: nothing of its origin came before
/// it, and all the tab's history but what was there before the app is of its
/// origin and in no frame. With pages of other origins or frames in it, it
/// cannot be told.
const AT_FIRST_PAGE: &str = "(before) => {\
    const visits = globalThis.navigation;\
    return visits?.currentEntry?.index === 0 && \
      history.length - visits.entries().length === before;\
    }";

/// The empty page a tab opens on.
const BLANK: &str = "about:blank";

/// What a tab's history needs remembered.
#[derive(Debug)]
pub(crate) struct History {
    /// How many entries the tab's history has before the app's first page.
    before: AtomicU64,
    /// The pages the last step is waiting for.
    coming: Mutex<Option<Coming>>,
}

/// Pages on their way after a step in the history.
#[derive(Debug)]
struct Coming {
    events: mpsc::UnboundedReceiver<BidiEvent>,
    /// The tab's or its frames' navigations that are not over: each context
    /// with its navigation's id.
    waits: Vec<(String, Value)>,
}

impl Coming {
    /// Notes an event, for a tab showing `top`.
    fn note(&mut self, event: &BidiEvent, top: &str) {
        let context = &event.params["context"];
        let shows = event.method == REALM_CREATED && event.params["sandbox"].is_null();
        let ends = ![REALM_CREATED, leaving::STARTED].contains(&event.method.as_str())
            && leaving::brings_no_page(event);
        self.waits.retain(|(waiting, navigation)| {
            let over =
                (shows && waiting != top) || (ends && event.params["navigation"] == *navigation);
            !(context == waiting && over)
        });
    }
}

impl History {
    pub(crate) fn of(kind: BrowserKind) -> Self {
        History {
            // Firefox puts the first page in the place of the empty one.
            before: AtomicU64::new(match kind {
                BrowserKind::Chrome => 1,
                BrowserKind::Firefox => 0,
            }),
            coming: Mutex::new(None),
        }
    }

    /// Whatever the tab has shown until now came before the app.
    pub(crate) async fn app_comes_next(
        &self,
        bidi: &BidiClient,
        context: &str,
    ) -> Result<(), BidiError> {
        let length = json!({
            "expression": "history.length",
            "target": {"context": context},
            "awaitPromise": false,
        });
        let answer = bidi.command("script.evaluate", length).await?;
        let length = answer["result"]["value"].as_u64();
        let length = length
            .ok_or_else(|| BidiError::Protocol(format!("history.length answered {answer}")))?;
        self.before.store(length, Ordering::Relaxed);
        Ok(())
    }

    /// Something else is happening: the last step is over.
    pub(crate) fn forget(&self) {
        if let Ok(mut coming) = self.coming.try_lock() {
            *coming = None;
        }
    }

    /// Ends when the pages the last step waits for are there, or are not
    /// coming, and the tab's page is to be marked; never without any.
    /// Cancel-safe.
    pub(crate) async fn arrived(&self, top: &str) {
        let mut coming = self.coming.lock().await;
        while let Some(on_the_way) = coming.as_mut() {
            if on_the_way.waits.is_empty() {
                *coming = None;
                return;
            }
            match on_the_way.events.recv().await {
                Some(event) => on_the_way.note(&event, top),
                // The connection closed; the probe's queue says so.
                None => break,
            }
        }
        std::future::pending().await
    }

    /// Goes one step, and says what that came to and whether the page that
    /// is there is to be marked now ([`arrived`](Self::arrived) says so
    /// later).
    pub(crate) async fn traverse(
        &self,
        bidi: &BidiClient,
        kind: BrowserKind,
        top: &str,
        step: HistoryStep,
    ) -> Result<(Traversed, bool), BidiError> {
        let mut coming = self.coming.lock().await;
        *coming = None;
        if step == HistoryStep::Back && self.at_first_page(bidi, top).await {
            return Ok((Traversed::NoStep, false));
        }
        let mut events = bidi.events_where(move |e| {
            e.method == REALM_CREATED || leaving::events(kind).contains(&e.method.as_str())
        });
        if !go(bidi, top, step).await? {
            return Ok((Traversed::NoStep, false));
        }
        let mut so_far = Vec::new();
        while let Ok(event) = events.try_recv() {
            so_far.push(event);
        }
        let started: Vec<&BidiEvent> = so_far
            .iter()
            .filter(|e| e.method == leaving::STARTED)
            .collect();
        let in_tab = started.iter().rev().find(|e| e.params["context"] == top);
        if in_tab.is_some_and(|e| e.params["url"] == BLANK) {
            return Ok((Traversed::BeforeTheApp, false));
        }
        let named = |e: &&BidiEvent| {
            let context = e.params["context"].as_str()?.to_owned();
            Some((context, e.params["navigation"].clone()))
        };
        let mut waits: Vec<(String, Value)> = match in_tab {
            Some(tab) => named(tab).into_iter().collect(),
            None => started.iter().filter_map(named).collect(),
        };
        if in_tab.is_none() && !waits.is_empty() {
            // Another tab of the session can be on its way somewhere too.
            let tree = bidi
                .command("browsingContext.getTree", json!({"root": top}))
                .await?;
            waits.retain(|(context, _)| holds(&tree["contexts"], context));
        }
        if waits.is_empty() {
            return Ok((Traversed::Went, true));
        }
        let mut on_the_way = Coming { events, waits };
        for event in &so_far {
            on_the_way.note(event, top);
        }
        *coming = Some(on_the_way);
        Ok((Traversed::Went, false))
    }

    async fn at_first_page(&self, bidi: &BidiClient, top: &str) -> bool {
        let before = self.before.load(Ordering::Relaxed);
        let ask = json!({
            "functionDeclaration": AT_FIRST_PAGE,
            "arguments": [{"type": "number", "value": before}],
            "target": {"context": top},
            "awaitPromise": false,
        });
        let answer = bidi.command("script.callFunction", ask).await;
        answer.is_ok_and(|a| a["result"]["value"] == true)
    }
}

/// Asks the browser to go one step, and says whether there was one.
async fn go(bidi: &BidiClient, top: &str, step: HistoryStep) -> Result<bool, BidiError> {
    let params = json!({"context": top, "delta": step.delta()});
    match bidi
        .command("browsingContext.traverseHistory", params)
        .await
    {
        Ok(_) => Ok(true),
        Err(BidiError::Command { error, .. }) if error == "no such history entry" => Ok(false),
        // Firefox waits a second for the step to be made. A page that the
        // app refuses to leave never makes it, and a slow one makes it later.
        Err(BidiError::Command { error, .. }) if error == "timeout" => Ok(true),
        Err(e) => Err(e),
    }
}

/// Whether `context` is among these contexts or in one of them.
fn holds(contexts: &Value, context: &str) -> bool {
    let mut contexts = contexts.as_array().into_iter().flatten();
    contexts.any(|c| c["context"] == context || holds(&c["children"], context))
}
