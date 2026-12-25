//! Code a page loads on demand.
//!
//! A page cannot watch its own `import()`, so its idle probe has to be told
//! that one is on its way (`import.started` in `spec/probe.md`). The browser
//! says so in its network events, and [`Imports`] picks those out, with the
//! document each is of: by the time that one is told it may be gone, and the
//! page after it has nothing to do with the module.
//!
//! The browser is slower to say that a page asked for a script than the
//! page is to say that it is idle: by a millisecond, or by ten on a busy
//! machine. So the word of a page that has loaded any script is kept
//! ([`Imports::hold`]) until the page has answered a call that asks nothing,
//! then the browser's cookie store, which is where requests go too, and then
//! the page once more if any was told something in the meantime. It has said
//! more by then, if there was more. These round trips are not among [`counts`](crate::counts), as
//! how often a page goes quiet on its way varies from run to run.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

use futures_util::{stream::FuturesUnordered, StreamExt as _};
use serde_json::Value;
use tokio::sync::mpsc;

use crate::{
    bidi::{Awaited, BidiClient, BidiEvent},
    browser::{user_context_of, REALM_CREATED},
};

/// The event that says that a page asked for something.
pub(crate) const REQUEST: &str = "network.beforeRequestSent";

/// Whether a request is for a script that the page may have asked for with
/// `import()`.
///
/// Chrome names the element that a script came from, and gives an `import()`
/// the stack of its caller, which what a module needs has not. So does a
/// script element that a script made, which the page's probe knows of.
/// Firefox says "script" of them all, but not of what a worker asks for.
fn may_be_import(params: &Value) -> bool {
    let request = &params["request"];
    if request["destination"] != "script" || !params["context"].is_string() {
        return false;
    }
    if params["redirectCount"].as_u64().unwrap_or(0) > 0 {
        return false;
    }
    let initiator = &params["initiator"];
    match request["initiatorType"].as_str() {
        Some("script") => initiator["type"] != "parser",
        Some(_) => false,
        None => initiator["type"] == "script" && initiator["stackTrace"].is_object(),
    }
}

/// Who is asked next, while the page's word that it is idle is kept.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Round {
    /// The browser's cookie store.
    Store,
    /// The page that Spul drives.
    Page,
}

/// A document to tell that a script it asked for is on its way.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Started {
    /// The document's window.
    pub(crate) realm: String,
    pub(crate) url: String,
}

/// The scripts asked for by the pages of a user context.
#[derive(Debug)]
pub(crate) struct Imports {
    started: mpsc::UnboundedReceiver<Started>,
    pages: Arc<Mutex<Pages>>,
    /// The connection's side of it, which goes with this.
    _tap: mpsc::UnboundedReceiver<BidiEvent>,
    telling: FuturesUnordered<Awaited>,
    /// The page's word that it is idle, until all it asked for before that
    /// has been told: it may yet say otherwise.
    held: Option<BidiEvent>,
    /// Whether the cookie store has been asked for since.
    past_store: bool,
    /// Whether a page has been told something since the last time that the
    /// one Spul drives was asked: a frame tells that one of its work.
    told_more: bool,
}

impl Imports {
    pub(crate) fn of(bidi: &BidiClient, user_context: &str) -> Self {
        let (tx, started) = mpsc::unbounded_channel();
        let pages = Arc::new(Mutex::new(Pages::default()));
        let hearing = pages.clone();
        let user_context = user_context.to_owned();
        let tap = bidi.events_where(move |event| {
            let mut pages = hearing.lock().expect("pages lock");
            if let Some(started) = pages.hear(event, &user_context) {
                let _ = tx.send(started);
            }
            false
        });
        Imports {
            started,
            pages,
            _tap: tap,
            telling: FuturesUnordered::new(),
            held: None,
            past_store: false,
            told_more: false,
        }
    }

    /// The scripts asked for since the last time.
    pub(crate) fn started(&mut self) -> Option<Started> {
        self.started.try_recv().ok()
    }

    /// Whether any page so far has loaded a script. One that has not may
    /// still import something, in a script of its own text: the first time,
    /// Spul can take it for idle too soon.
    pub(crate) fn load_code(&self) -> bool {
        let pages = self.pages.lock().expect("pages lock");
        pages.load_code
    }

    /// Notes that a page is being told, until it has replied.
    pub(crate) fn telling(&mut self, reply: Awaited) {
        self.told_more = true;
        self.asking(reply);
    }

    /// Notes that something else is being asked, until it has replied.
    pub(crate) fn asking(&mut self, reply: Awaited) {
        self.telling.push(reply);
    }

    /// Whether every page that was told has replied.
    pub(crate) fn told(&self) -> bool {
        self.telling.is_empty()
    }

    /// Waits for a page's reply, or for a script asked for. Cancel-safe.
    pub(crate) async fn progress(&mut self) -> Option<Started> {
        tokio::select! {
            Some(started) = self.started.recv() => Some(started),
            // One that failed told a page that is gone, or has no probe.
            Some(_) = self.telling.next() => None,
            else => std::future::pending().await,
        }
    }

    /// Keeps the page's word that it is idle until every page has replied,
    /// or drops it: it has said something else since.
    pub(crate) fn hold(&mut self, idle: Option<BidiEvent>) {
        self.held = idle;
        self.past_store = false;
        self.told_more = false;
    }

    /// What to ask next while it is kept, or `None` once its word counts.
    pub(crate) fn next_round(&mut self) -> Option<Round> {
        if !std::mem::replace(&mut self.past_store, true) {
            Some(Round::Store)
        } else if std::mem::take(&mut self.told_more) {
            Some(Round::Page)
        } else {
            None
        }
    }

    pub(crate) fn take_held(&mut self) -> Option<BidiEvent> {
        self.held.take()
    }

    pub(crate) fn holds(&self) -> bool {
        self.held.is_some()
    }
}

/// The pages of a user context.
#[derive(Debug, Default)]
struct Pages {
    /// The window each browsing context shows.
    realms: HashMap<String, String>,
    /// Whether any has asked for a script. Not kept for each: a browser can
    /// ask for a page's first ones before it says that there is a new page.
    load_code: bool,
}

impl Pages {
    fn hear(&mut self, event: &BidiEvent, user_context: &str) -> Option<Started> {
        let params = &event.params;
        let context = params["context"].as_str()?;
        if event.method == REALM_CREATED {
            // A sandbox shares the page, not its globals.
            if params["sandbox"].is_null() && user_context_of(params) == user_context {
                let realm = params["realm"].as_str()?;
                self.realms.insert(context.to_owned(), realm.to_owned());
            }
            return None;
        }
        if event.method != REQUEST || params["request"]["destination"] != "script" {
            return None;
        }
        let realm = self.realms.get(context)?;
        self.load_code = true;
        may_be_import(params).then_some(())?;
        Some(Started {
            realm: realm.clone(),
            url: params["request"]["url"].as_str()?.to_owned(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn request(destination: &str, initiator_type: Value, initiator: Value) -> Value {
        json!({
            "context": "tab",
            "redirectCount": 0,
            "initiator": initiator,
            "request": {
                "url": "http://a.test/page.js",
                "destination": destination,
                "initiatorType": initiator_type,
            },
        })
    }

    #[test]
    fn only_what_may_be_an_import_is_told() {
        let stack = json!({"type": "script", "stackTrace": {"callFrames": []}});
        let firefox = json!({"type": "other"});
        for (destination, kind, initiator) in [
            ("script", Value::Null, &stack),
            ("script", json!("script"), &firefox),
        ] {
            let params = request(destination, kind, initiator.clone());
            assert!(may_be_import(&params), "{params}");
        }
        let tag = json!({"type": "parser", "lineNumber": 0});
        let needed = json!({"type": "script", "lineNumber": 0});
        for (destination, kind, initiator) in [
            ("script", json!("script"), &tag),
            ("script", Value::Null, &needed),
            ("script", Value::Null, &firefox),
            ("script", json!("link"), &firefox),
            ("style", json!("link"), &stack),
            ("worker", Value::Null, &firefox),
        ] {
            let params = request(destination, kind, initiator.clone());
            assert!(!may_be_import(&params), "{params}");
        }
        // One a worker made names no page.
        let mut params = request("script", Value::Null, stack);
        params["context"] = Value::Null;
        assert!(!may_be_import(&params));
    }

    #[test]
    fn a_script_is_of_the_document_that_was_there_when_it_was_asked_for() {
        let mut pages = Pages::default();
        let realm = |context: &str, realm: &str, user: &str, sandbox: Value| BidiEvent {
            method: REALM_CREATED.into(),
            params: json!({
                "context": context, "realm": realm, "userContext": user, "sandbox": sandbox,
            }),
        };
        let asked = BidiEvent {
            method: REQUEST.into(),
            params: request("script", json!("script"), json!({"type": "other"})),
        };
        let mut hear = |event: &BidiEvent| {
            let started = pages.hear(event, "mine");
            (started.map(|s| s.realm), pages.load_code)
        };
        let told = |realm: &str| (Some(realm.to_owned()), true);
        // Another user context's tab is not ours to tell.
        assert_eq!(
            hear(&realm("tab", "0", "other", Value::Null)),
            (None, false)
        );
        assert_eq!(hear(&asked), (None, false));
        assert_eq!(hear(&realm("tab", "1", "mine", Value::Null)), (None, false));
        assert_eq!(hear(&asked), told("1"));
        hear(&realm("tab", "2", "mine", json!("tools")));
        hear(&realm("frame", "3", "mine", Value::Null));
        assert_eq!(hear(&asked), told("1"));
        hear(&realm("tab", "4", "mine", Value::Null));
        assert_eq!(hear(&asked), told("4"));
    }
}
