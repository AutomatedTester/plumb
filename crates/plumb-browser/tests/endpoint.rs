//! An unchanged BiDi client driving Chrome through Plumb's endpoint.

mod support;

use std::sync::Arc;

use futures_util::{SinkExt, StreamExt};
use plumb_browser::{
    chromium::LaunchOptions,
    endpoint::{Endpoint, Timelines},
};
use plumb_protocol::timeline::Stream;
use plumb_timeline::TimelineWriter;
use serde_json::{json, Value};
use support::{serve, within, FakeTimeline};
use tokio::net::TcpStream;
use tokio_tungstenite::{tungstenite::Message, MaybeTlsStream, WebSocketStream};

type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;

/// A minimal BiDi client, as an external suite would be.
struct Client {
    socket: Socket,
    next_id: u64,
    /// Everything received, in order.
    seen: Vec<Value>,
}

impl Client {
    async fn connect(url: &str) -> Self {
        let (socket, _) = tokio_tungstenite::connect_async(url).await.unwrap();
        Self {
            socket,
            next_id: 1,
            seen: Vec::new(),
        }
    }

    async fn send_raw(&mut self, text: &str) {
        self.socket
            .send(Message::Text(text.to_owned().into()))
            .await
            .unwrap();
    }

    async fn recv(&mut self) -> Value {
        loop {
            match self.socket.next().await.expect("endpoint hung up").unwrap() {
                Message::Text(t) => {
                    let v: Value = serde_json::from_str(&t).unwrap();
                    self.seen.push(v.clone());
                    return v;
                }
                Message::Close(_) => panic!("endpoint closed"),
                _ => continue,
            }
        }
    }

    /// Sends a command and returns its reply, keeping events seen meanwhile.
    async fn call(&mut self, method: &str, params: Value) -> Value {
        let id = self.next_id;
        self.next_id += 1;
        self.send_raw(&json!({"id": id, "method": method, "params": params}).to_string())
            .await;
        loop {
            let message = within(self.recv()).await;
            if message["id"] == id {
                return message;
            }
        }
    }

    /// Waits for an event, keeping everything seen meanwhile.
    async fn event(&mut self, method: &str) -> Value {
        if let Some(e) = self.seen.iter().find(|m| m["method"] == method) {
            return e.clone();
        }
        loop {
            let message = within(self.recv()).await;
            if message["method"] == method {
                return message;
            }
        }
    }
}

async fn endpoint() -> Option<(Endpoint, Arc<FakeTimeline>)> {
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

#[tokio::test]
async fn a_bidi_client_drives_chrome_through_plumb_and_the_session_is_recorded() {
    let Some((endpoint, timeline)) = endpoint().await else {
        return;
    };
    let mut client = Client::connect(&endpoint.url()).await;

    let new = client
        .call("session.new", json!({"capabilities": {}}))
        .await;
    assert_eq!(new["type"], "success", "{new}");
    assert_eq!(new["result"]["capabilities"]["browserName"], "chrome");

    let tree = client
        .call("browsingContext.getTree", json!({"maxDepth": 0}))
        .await;
    let context = tree["result"]["contexts"][0]["context"].clone();

    let subscribed = client
        .call("session.subscribe", json!({"events": ["log.entryAdded"]}))
        .await;
    assert_eq!(subscribed["type"], "success", "{subscribed}");

    let url = serve("<script>console.log('through plumb')</script>").await;
    let navigated = client
        .call(
            "browsingContext.navigate",
            json!({"context": context, "url": url, "wait": "complete"}),
        )
        .await;
    assert_eq!(navigated["type"], "success", "{navigated}");
    let log = client.event("log.entryAdded").await;
    assert_eq!(log["params"]["text"], "through plumb");

    let ended = client.call("session.end", json!({})).await;
    assert_eq!(ended["type"], "success", "{ended}");
    within(endpoint.next_finished()).await.unwrap();

    // The client only got what it subscribed to.
    assert!(
        !client.seen.iter().any(|m| m["method"]
            .as_str()
            .is_some_and(|m| m.starts_with("network."))),
        "network events leaked to the client: {:?}",
        client.seen
    );

    let events = timeline.events();
    let commands: Vec<_> = events
        .iter()
        .filter(|e| e.stream == Stream::Action && e.body["command"].is_string())
        .map(|e| e.body["command"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(
        commands,
        [
            "session.new",
            "browsingContext.getTree",
            "session.subscribe",
            "browsingContext.navigate",
            "session.end"
        ]
    );
    let navigate = events
        .iter()
        .position(|e| e.body["command"] == "browsingContext.navigate")
        .unwrap();
    assert_eq!(events[navigate].body["source"], "bidi");
    assert_eq!(events[navigate].body["params"]["url"], url.as_str());
    let cause = events[navigate]
        .cause
        .clone()
        .expect("commands carry a cause");
    assert!(
        events.iter().any(|e| e.stream == Stream::Action
            && e.body["reply_to"] == events[navigate].body["id"]
            && e.body["ok"] == true),
        "{events:?}"
    );
    assert!(
        events.iter().any(|e| e.stream == Stream::Network
            && e.body["url"] == url.as_str()
            && e.body["phase"] == "request"),
        "{events:?}"
    );
    assert!(
        events
            .iter()
            .any(|e| e.stream == Stream::Log && e.body["text"] == "through plumb"),
        "{events:?}"
    );
    assert!(
        events[navigate..]
            .iter()
            .any(|e| e.stream == Stream::Frame && e.cause.as_ref() == Some(&cause)),
        "no frame after navigate: {events:?}"
    );
    let declared = timeline.nondeterminism.lock().unwrap().clone();
    assert!(declared.contains(&"wall-clock".to_owned()), "{declared:?}");
    assert!(declared.contains(&"no-probe".to_owned()), "{declared:?}");
}

#[tokio::test]
async fn a_command_before_session_new_is_refused_without_starting_a_browser() {
    let Some((endpoint, timeline)) = endpoint().await else {
        return;
    };
    let mut client = Client::connect(&endpoint.url()).await;
    let refused = client.call("browsingContext.getTree", json!({})).await;
    assert_eq!(refused["type"], "error");
    assert_eq!(refused["error"], "invalid session id");
    assert!(timeline.events().is_empty());
}

#[tokio::test]
async fn text_that_is_not_a_command_gets_an_error_without_an_id() {
    let Some((endpoint, _)) = endpoint().await else {
        return;
    };
    let mut client = Client::connect(&endpoint.url()).await;
    client.send_raw("this is not json").await;
    let reply = within(client.recv()).await;
    assert_eq!(reply["type"], "error");
    assert_eq!(reply["id"], Value::Null);
    assert_eq!(reply["error"], "invalid argument");
}
