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

/// The event that says a page set off.
pub(crate) const STARTED: &str = "browsingContext.navigationStarted";

/// The events that say a page set off, or that it is staying.
///
/// Chrome reports `navigationFailed` whenever no page comes. Firefox reports
/// a download, and tells of the rest only in its network events.
pub(crate) fn events(kind: BrowserKind) -> &'static [&'static str] {
    match kind {
        BrowserKind::Chrome => &[
            STARTED,
            "browsingContext.navigationFailed",
            "browsingContext.navigationAborted",
        ],
        BrowserKind::Firefox => &[
            STARTED,
            "browsingContext.navigationFailed",
            "browsingContext.downloadWillBegin",
            "network.responseStarted",
            "network.fetchError",
        ],
    }
}

/// Whether `event` is one of [`events`] and of `context`.
fn is_about(event: &BidiEvent, kind: BrowserKind, context: &str) -> bool {
    event.params["context"] == context && events(kind).contains(&event.method.as_str())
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

    /// Those of one context alone. A browser whose own page nobody drives
    /// never reads them, and would keep every other tab's until it closed.
    pub(crate) fn of_context(bidi: &BidiClient, kind: BrowserKind, context: &str) -> Self {
        let context = context.to_owned();
        Navigations {
            events: bidi.events_where(move |e| is_about(e, kind, &context)),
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
            if event.method == STARTED {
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
pub(crate) fn brings_no_page(event: &BidiEvent) -> bool {
    match event.method.as_str() {
        // When a second navigation replaces the first, Firefox reports the
        // first one's request as aborted, under the second one's id.
        "network.fetchError" => return event.params["errorText"] != "NS_BINDING_ABORTED",
        "network.responseStarted" => {}
        _ => return true,
    }
    let response = &event.params["response"];
    let status = response["status"].as_u64();
    if matches!(status, Some(204 | 205)) {
        return true;
    }
    // Firefox says nothing more once a redirect hands over to another
    // program, such as `mailto:`.
    let redirects = matches!(status, Some(300..=399));
    let headers = response["headers"].as_array().into_iter().flatten();
    let is_location = |name: &str| name.eq_ignore_ascii_case("location");
    redirects
        && headers
            .filter(|h| h["name"].as_str().is_some_and(is_location))
            .filter_map(|h| h["value"]["value"].as_str())
            .any(leaves_the_browser)
}

/// Whether a redirect's target is an absolute URL the browser hands to
/// another program. A relative one stays on the server.
fn leaves_the_browser(location: &str) -> bool {
    let Some((scheme, _)) = location.trim().split_once(':') else {
        return false;
    };
    let is_scheme = scheme.starts_with(|c: char| c.is_ascii_alphabetic())
        && scheme
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c));
    is_scheme && !["http", "https"].contains(&scheme.to_ascii_lowercase().as_str())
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

    #[test]
    fn a_page_keeps_no_other_tabs_events() {
        let response = event("network.responseStarted", "1", json!({}));
        assert!(is_about(&response, BrowserKind::Firefox, "tab"));
        assert!(!is_about(&response, BrowserKind::Firefox, "another"));
        assert!(!is_about(&response, BrowserKind::Chrome, "tab"));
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
    async fn only_no_content_or_a_redirect_out_of_the_browser_brings_no_page() {
        let response = |status: u64, location: &str| {
            let location =
                json!({"name": "Location", "value": {"type": "string", "value": location}});
            event(
                "network.responseStarted",
                "1",
                json!({"response": {"status": status, "headers": [location]}}),
            )
        };
        for (status, location) in [
            (200, "mailto:a@b.test"),
            (302, "http://a.test/"),
            (302, "HTTPS://a.test/"),
            (302, "/at/10:30"),
            (302, "next?at=10:30"),
        ] {
            let events = vec![started("1", "/x"), response(status, location)];
            assert_eq!(after(events).await, None, "{status} {location}");
        }
        for (status, location) in [(204, ""), (205, ""), (302, "mailto:a@b.test")] {
            let events = vec![started("1", "/x"), response(status, location)];
            let url = after(events).await;
            assert_eq!(url.as_deref(), Some("/x"), "{status} {location}");
        }
    }

    #[tokio::test]
    async fn a_request_that_fails_brings_no_page_unless_another_replaced_it() {
        let failed = |why: &str| event("network.fetchError", "1", json!({"errorText": why}));
        let events = vec![started("1", "/x"), failed("NS_ERROR_NET_RESET")];
        assert_eq!(after(events).await.as_deref(), Some("/x"));
        let events = vec![started("1", "/x"), failed("NS_BINDING_ABORTED")];
        assert_eq!(after(events).await, None);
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
