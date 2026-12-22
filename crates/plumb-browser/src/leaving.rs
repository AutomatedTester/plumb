//! Navigations that bring no page.
//!
//! The idle probe keeps a page busy from the moment it sets off for another
//! one (see "Leaving the page" in `spec/probe.md`), and the page never hears
//! that none is coming: a download, a 204 or a failure. The browser says so
//! in its navigation events, and [`Navigations`] picks those out.

use tokio::sync::mpsc;

use crate::{
    bidi::{BidiClient, BidiEvent},
    browser::BrowserKind,
};

/// The events that say a page set off, or that it is staying.
///
/// Chrome reports `navigationFailed` for a download and a 204 too. Firefox
/// reports only the download, and a 204 only as a response that starts and
/// never completes.
pub(crate) fn events(kind: BrowserKind) -> &'static [&'static str] {
    match kind {
        BrowserKind::Chrome => &[
            "browsingContext.navigationStarted",
            "browsingContext.navigationFailed",
            "browsingContext.navigationAborted",
        ],
        BrowserKind::Firefox => &[
            "browsingContext.navigationStarted",
            "browsingContext.navigationFailed",
            "browsingContext.downloadWillBegin",
            "network.responseStarted",
        ],
    }
}

/// The navigation events of a connection, and the latest navigation.
#[derive(Debug)]
pub(crate) struct Navigations {
    events: mpsc::UnboundedReceiver<BidiEvent>,
    /// The navigation that started last, as `(id, url)`.
    latest: Option<(String, String)>,
}

impl Navigations {
    pub(crate) fn of(bidi: &BidiClient, kind: BrowserKind) -> Self {
        Navigations {
            events: bidi.events_where(move |e| events(kind).contains(&e.method.as_str())),
            latest: None,
        }
    }

    /// Waits until the context's latest navigation ended without a page, and
    /// says which URL it was for. Cancel-safe.
    pub(crate) async fn stayed(&mut self, context: &str) -> String {
        let mut ended = None;
        loop {
            // A navigation that another replaced fails as that one starts,
            // so all there is to know is read before saying that none came.
            let event = match self.events.try_recv() {
                Ok(event) => event,
                Err(_) => {
                    if let Some(url) = ended.take() {
                        return url;
                    }
                    match self.events.recv().await {
                        Some(event) => event,
                        // The connection closed; the probe's queue says so.
                        None => std::future::pending().await,
                    }
                }
            };
            if event.params["context"] != context {
                continue;
            }
            let Some(id) = event.params["navigation"].as_str() else {
                continue;
            };
            if event.method == "browsingContext.navigationStarted" {
                let url = event.params["url"].as_str().unwrap_or_default();
                self.latest = Some((id.to_owned(), url.to_owned()));
                ended = None;
            } else if brings_no_page(&event)
                && self.latest.as_ref().is_some_and(|(latest, _)| latest == id)
            {
                ended = self.latest.take().map(|(_, url)| url);
            }
        }
    }
}

/// Whether an event of a navigation, not its start, says it brings no page.
fn brings_no_page(event: &BidiEvent) -> bool {
    event.method != "network.responseStarted"
        || matches!(event.params["response"]["status"].as_u64(), Some(204 | 205))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    fn event(method: &str, id: &str, more: Value) -> BidiEvent {
        let mut params = json!({"context": "tab", "navigation": id});
        if let (Value::Object(p), Value::Object(more)) = (&mut params, more) {
            p.extend(more);
        }
        BidiEvent {
            method: method.into(),
            params,
        }
    }

    /// What `stayed` says after these events, or `None` if it goes on
    /// waiting.
    async fn after(events: Vec<BidiEvent>) -> Option<String> {
        let (tx, rx) = mpsc::unbounded_channel();
        for event in events {
            tx.send(event).unwrap();
        }
        let mut navigations = Navigations {
            events: rx,
            latest: None,
        };
        tokio::time::timeout(
            std::time::Duration::from_millis(20),
            navigations.stayed("tab"),
        )
        .await
        .ok()
    }

    fn started(id: &str, url: &str) -> BidiEvent {
        event("browsingContext.navigationStarted", id, json!({"url": url}))
    }

    fn failed(id: &str) -> BidiEvent {
        event("browsingContext.navigationFailed", id, json!({}))
    }

    #[tokio::test]
    async fn a_failed_navigation_names_the_url_it_started_for() {
        let url = after(vec![started("1", "http://a.test/x"), failed("1")]).await;
        assert_eq!(url.as_deref(), Some("http://a.test/x"));
    }

    #[tokio::test]
    async fn a_navigation_another_replaced_says_nothing() {
        let replaced = vec![started("1", "/x"), failed("1"), started("2", "/x")];
        assert_eq!(after(replaced).await, None);
        let replaced = vec![started("1", "/x"), started("2", "/x"), failed("1")];
        assert_eq!(after(replaced).await, None);
    }

    #[tokio::test]
    async fn only_a_response_with_no_content_brings_no_page() {
        let response = |status: u64| {
            event(
                "network.responseStarted",
                "1",
                json!({"response": {"status": status}}),
            )
        };
        assert_eq!(after(vec![started("1", "/x"), response(200)]).await, None);
        let url = after(vec![started("1", "/x"), response(204)]).await;
        assert_eq!(url.as_deref(), Some("/x"));
    }

    #[tokio::test]
    async fn a_frames_navigation_is_not_the_pages() {
        let mut events = vec![started("1", "/x"), failed("1")];
        for event in &mut events {
            event.params["context"] = json!("frame");
        }
        assert_eq!(after(events).await, None);
    }
}
