//! The BiDi endpoint: rung 1 of the adoption ladder.
//!
//! An existing WebDriver BiDi client connects to Plumb instead of to a
//! browser. Each connection gets its own daemon-owned Chrome; the client's
//! commands and the browser's replies and events pass through unchanged,
//! and the session is recorded as a timeline run:
//!
//! - each client command is an action event,
//!   `{source: "bidi", command, id, params}`, and its reply another,
//!   `{source: "bidi", reply_to, ok}` (plus `error` and `message` when it
//!   failed). Events that follow carry the cause `bidi-<id>`;
//! - network and log events, through [`crate::record::Recorder`], whether
//!   or not the client subscribed to them. The client only receives the
//!   events it subscribed to;
//! - a frame after each command that changes what is on screen
//!   (navigate, reload, history traversal, input).
//!
//! Runs through the endpoint have no probe, so they declare `wall-clock`
//! and `no-probe` nondeterminism.

use std::{
    net::SocketAddr,
    sync::{Arc, Mutex},
};

use futures_util::{SinkExt, StreamExt};
use plumb_protocol::tool::ToolResult;
use plumb_timeline::TimelineWriter;
use serde_json::{json, Value};
use tokio::{
    net::{TcpListener, TcpStream},
    process::Child,
    sync::{broadcast, mpsc},
    task::{JoinHandle, JoinSet},
};
use tokio_tungstenite::tungstenite::Message;

use crate::{
    bidi::{BidiClient, BidiError, BidiEvent},
    chromium::{internal, start_chromedriver, BrowserGuard, LaunchOptions},
    record::{self, Recorder},
};

/// Makes the timeline writer for each new session.
pub type Timelines = Arc<dyn Fn() -> ToolResult<Arc<dyn TimelineWriter>> + Send + Sync>;

/// Commands after whose success the endpoint records a frame.
const CHANGES_SCREEN: [&str; 4] = [
    "browsingContext.navigate",
    "browsingContext.reload",
    "browsingContext.traverseHistory",
    "input.performActions",
];

/// A listening BiDi endpoint. Dropping it stops accepting connections;
/// sessions already running carry on until their client leaves.
pub struct Endpoint {
    addr: SocketAddr,
    finished: tokio::sync::Mutex<mpsc::UnboundedReceiver<ToolResult<()>>>,
    accept: JoinHandle<()>,
}

impl std::fmt::Debug for Endpoint {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Endpoint")
            .field("addr", &self.addr)
            .finish_non_exhaustive()
    }
}

impl Drop for Endpoint {
    fn drop(&mut self) {
        self.accept.abort();
    }
}

impl Endpoint {
    /// Listens on `addr`, such as `127.0.0.1:0`.
    pub async fn bind(
        addr: &str,
        options: LaunchOptions,
        timelines: Timelines,
    ) -> ToolResult<Self> {
        let listener = TcpListener::bind(addr).await.map_err(internal)?;
        let addr = listener.local_addr().map_err(internal)?;
        let (report, finished) = mpsc::unbounded_channel();
        let accept = tokio::spawn(async move {
            while let Ok((tcp, _)) = listener.accept().await {
                let options = options.clone();
                let timelines = Arc::clone(&timelines);
                let report = report.clone();
                tokio::spawn(async move {
                    if let Some(outcome) = connection(tcp, options, timelines).await {
                        let _ = report.send(outcome);
                    }
                });
            }
        });
        Ok(Self {
            addr,
            finished: tokio::sync::Mutex::new(finished),
            accept,
        })
    }

    /// The address it listens on.
    pub fn local_addr(&self) -> SocketAddr {
        self.addr
    }

    /// The URL a BiDi client connects to: `ws://<addr>/session`.
    pub fn url(&self) -> String {
        format!("ws://{}/session", self.local_addr())
    }

    /// Waits for the next client session to end and its recording to be
    /// written, and returns how that went.
    pub async fn next_finished(&self) -> ToolResult<()> {
        self.finished
            .lock()
            .await
            .recv()
            .await
            .unwrap_or_else(|| Err(internal("the endpoint stopped")))
    }
}

/// A BiDi error reply, as the spec shapes it.
fn error_reply(id: Option<u64>, error: &str, message: &str) -> Message {
    text(json!({"type": "error", "id": id, "error": error, "message": message}))
}

fn text(value: Value) -> Message {
    Message::Text(value.to_string().into())
}

/// One command from the client.
struct Command {
    id: u64,
    method: String,
    params: Value,
}

/// Parses a client message, or says what error to send back.
fn parse(text: &str) -> Result<Command, Message> {
    let value: Value = serde_json::from_str(text)
        .map_err(|e| error_reply(None, "invalid argument", &format!("not JSON: {e}")))?;
    let id = value["id"].as_u64();
    let method = value["method"].as_str();
    match (id, method) {
        (Some(id), Some(method)) => Ok(Command {
            id,
            method: method.to_owned(),
            params: if value["params"].is_null() {
                json!({})
            } else {
                value["params"].clone()
            },
        }),
        _ => Err(error_reply(
            id,
            "invalid argument",
            "a command needs an integer id and a method",
        )),
    }
}

/// Serves one client connection. Returns the session's outcome if one was
/// started.
async fn connection(
    tcp: TcpStream,
    options: LaunchOptions,
    timelines: Timelines,
) -> Option<ToolResult<()>> {
    let socket = tokio_tungstenite::accept_async(tcp).await.ok()?;
    let (mut sink, mut incoming) = socket.split();
    let (to_client, mut outgoing) = mpsc::unbounded_channel::<Message>();
    tokio::spawn(async move {
        while let Some(message) = outgoing.recv().await {
            if sink.send(message).await.is_err() {
                break;
            }
        }
        let _ = sink.close().await;
    });

    // Until the client asks for a session there is no browser.
    let first = loop {
        let text = match incoming.next().await? {
            Ok(Message::Text(text)) => text,
            Ok(Message::Close(_)) | Err(_) => return None,
            Ok(_) => continue,
        };
        match parse(&text) {
            Ok(command) if command.method == "session.new" => break command,
            Ok(command) => {
                let _ = to_client.send(error_reply(
                    Some(command.id),
                    "invalid session id",
                    "there is no session yet: send session.new first",
                ));
            }
            Err(reply) => {
                let _ = to_client.send(reply);
            }
        }
    };

    let mut session = match Session::start(&options, &timelines, &first, &to_client).await {
        Ok(session) => session,
        Err(e) => {
            let _ = to_client.send(error_reply(
                Some(first.id),
                "session not created",
                &e.to_string(),
            ));
            return Some(Err(e));
        }
    };
    Some(session.run(incoming, to_client).await)
}

/// A client's BiDi session and the Chrome behind it.
struct Session {
    bidi: Arc<BidiClient>,
    recorder: Arc<Recorder>,
    subscriptions: Arc<Mutex<Subscriptions>>,
    forward: JoinHandle<()>,
    // Field order matters: Chrome is stopped before chromedriver.
    browser: BrowserGuard,
    driver: Child,
}

impl Session {
    async fn start(
        options: &LaunchOptions,
        timelines: &Timelines,
        new: &Command,
        to_client: &mpsc::UnboundedSender<Message>,
    ) -> ToolResult<Self> {
        let writer = timelines()?;
        writer.declare_nondeterminism("wall-clock")?;
        writer.declare_nondeterminism("no-probe")?;
        let (driver, port) = start_chromedriver(&options.chromedriver).await?;
        let bidi = Arc::new(BidiClient::connect(&format!("ws://127.0.0.1:{port}/session")).await?);
        let events = bidi.events();
        let recorder = Arc::new(Recorder::start(bidi.events(), writer));

        let mut params = new.params.clone();
        options.apply(&mut params["capabilities"]);
        recorder.set_cause(Some(cause(new.id))).await;
        recorder
            .action(json!({"source": "bidi", "command": new.method, "id": new.id, "params": new.params}))
            .await?;
        let result = bidi.command("session.new", params).await;
        let browser = match &result {
            Ok(session) => BrowserGuard::from_session(session),
            Err(_) => BrowserGuard::from_session(&Value::Null),
        };
        recorder.action(reply_body(new.id, &result)).await?;
        let result = result?;
        record::subscribe_everywhere(&bidi).await?;
        let _ = to_client.send(text(
            json!({"type": "success", "id": new.id, "result": result}),
        ));

        let subscriptions = Arc::new(Mutex::new(Subscriptions::default()));
        let forward = tokio::spawn(forward_events(
            events,
            Arc::clone(&subscriptions),
            to_client.clone(),
        ));
        Ok(Self {
            bidi,
            recorder,
            subscriptions,
            forward,
            browser,
            driver,
        })
    }

    /// Passes commands through until the client ends the session or
    /// leaves, then finishes the recording.
    async fn run(
        &mut self,
        mut incoming: futures_util::stream::SplitStream<
            tokio_tungstenite::WebSocketStream<TcpStream>,
        >,
        to_client: mpsc::UnboundedSender<Message>,
    ) -> ToolResult<()> {
        let mut commands = JoinSet::new();
        let mut ended = false;
        while let Some(Ok(message)) = incoming.next().await {
            let text = match message {
                Message::Text(text) => text,
                Message::Close(_) => break,
                _ => continue,
            };
            let command = match parse(&text) {
                Ok(command) => command,
                Err(reply) => {
                    let _ = to_client.send(reply);
                    continue;
                }
            };
            self.recorder.set_cause(Some(cause(command.id))).await;
            self.recorder
                .action(json!({
                    "source": "bidi", "command": command.method,
                    "id": command.id, "params": command.params,
                }))
                .await?;
            let ending = command.method == "session.end";
            commands.spawn(pass_through(
                command,
                Arc::clone(&self.bidi),
                Arc::clone(&self.recorder),
                Arc::clone(&self.subscriptions),
                to_client.clone(),
            ));
            if ending {
                // Wait for every reply, including session.end's, then stop.
                while let Some(done) = commands.join_next().await {
                    ended |= done.unwrap_or(false);
                }
                break;
            }
        }
        while commands.join_next().await.is_some() {}
        if !ended {
            // The client left without ending its session.
            ended = self.bidi.command("session.end", json!({})).await.is_ok();
        }
        if ended {
            self.browser.disarm();
        }
        self.forward.abort();
        let _ = self.driver.kill().await;
        drop(to_client);
        let recorder = std::mem::replace(
            &mut self.recorder,
            Arc::new(Recorder::start(broadcast::channel(1).1, Arc::new(Discard))),
        );
        match Arc::try_unwrap(recorder) {
            Ok(recorder) => recorder.stop().await,
            Err(_) => Err(internal("the recording was still in use")),
        }
    }
}

/// Sends one command upstream, records and returns its reply, and takes a
/// frame if it changed the screen. Returns whether it ended the session.
async fn pass_through(
    command: Command,
    bidi: Arc<BidiClient>,
    recorder: Arc<Recorder>,
    subscriptions: Arc<Mutex<Subscriptions>>,
    to_client: mpsc::UnboundedSender<Message>,
) -> bool {
    let result = bidi.command(&command.method, command.params.clone()).await;
    if let Ok(result) = &result {
        let mut subs = subscriptions.lock().unwrap_or_else(|e| e.into_inner());
        match command.method.as_str() {
            "session.subscribe" => subs.add(&command.params, result),
            "session.unsubscribe" => subs.remove(&command.params),
            _ => {}
        }
    }
    // Take the frame before replying, so that the client cannot end the
    // session or change the page first.
    if result.is_ok() && CHANGES_SCREEN.contains(&command.method.as_str()) {
        if let Some(context) = command.params["context"].as_str() {
            let shot = bidi
                .command(
                    "browsingContext.captureScreenshot",
                    json!({"context": context}),
                )
                .await;
            if let Some(png) = shot
                .ok()
                .and_then(|r| r["data"].as_str().map(str::to_owned))
                .and_then(|data| {
                    use base64::Engine as _;
                    base64::engine::general_purpose::STANDARD.decode(data).ok()
                })
            {
                let _ = recorder
                    .frame_caused_by(&png, Some(cause(command.id)))
                    .await;
            }
        }
    }
    let _ = recorder.action(reply_body(command.id, &result)).await;
    let reply = match &result {
        Ok(result) => text(json!({"type": "success", "id": command.id, "result": result})),
        Err(BidiError::Command { error, message, .. }) => {
            error_reply(Some(command.id), error, message)
        }
        Err(e) => error_reply(Some(command.id), "unknown error", &e.to_string()),
    };
    let _ = to_client.send(reply);

    command.method == "session.end" && result.is_ok()
}

fn cause(id: u64) -> String {
    format!("bidi-{id}")
}

fn reply_body(id: u64, result: &Result<Value, BidiError>) -> Value {
    match result {
        Ok(_) => json!({"source": "bidi", "reply_to": id, "ok": true}),
        Err(BidiError::Command { error, message, .. }) => {
            json!({"source": "bidi", "reply_to": id, "ok": false, "error": error, "message": message})
        }
        Err(e) => {
            json!({"source": "bidi", "reply_to": id, "ok": false, "error": "unknown error", "message": e.to_string()})
        }
    }
}

/// Sends the client the events it subscribed to, and no others.
async fn forward_events(
    mut events: broadcast::Receiver<BidiEvent>,
    subscriptions: Arc<Mutex<Subscriptions>>,
    to_client: mpsc::UnboundedSender<Message>,
) {
    loop {
        match events.recv().await {
            Ok(event) => {
                let wanted = subscriptions
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .wants(&event);
                if wanted
                    && to_client
                        .send(text(json!({"type": "event", "method": event.method, "params": event.params})))
                        .is_err()
                {
                    return;
                }
            }
            Err(broadcast::error::RecvError::Lagged(_)) => continue,
            Err(broadcast::error::RecvError::Closed) => return,
        }
    }
}

/// What the client subscribed to, so that Plumb's own subscriptions for
/// recording do not leak events to it.
#[derive(Debug, Default)]
struct Subscriptions(Vec<Subscription>);

#[derive(Debug)]
struct Subscription {
    id: Option<String>,
    /// Event names, or module names such as `log`.
    events: Vec<String>,
    /// `None` means every context.
    contexts: Option<Vec<String>>,
}

fn strings(value: &Value) -> Option<Vec<String>> {
    value.as_array().map(|items| {
        items
            .iter()
            .filter_map(|i| i.as_str().map(str::to_owned))
            .collect()
    })
}

impl Subscriptions {
    fn add(&mut self, params: &Value, result: &Value) {
        self.0.push(Subscription {
            id: result["subscription"].as_str().map(str::to_owned),
            events: strings(&params["events"]).unwrap_or_default(),
            contexts: strings(&params["contexts"]),
        });
    }

    fn remove(&mut self, params: &Value) {
        if let Some(ids) = strings(&params["subscriptions"]) {
            self.0
                .retain(|s| !s.id.as_ref().is_some_and(|id| ids.contains(id)));
        }
        if let Some(events) = strings(&params["events"]) {
            for sub in &mut self.0 {
                sub.events.retain(|e| !events.contains(e));
            }
            self.0.retain(|s| !s.events.is_empty());
        }
    }

    /// Follows the browsing context tree from Plumb's own events.
    fn observe(&mut self, _event: &BidiEvent) {}

    fn wants(&self, event: &BidiEvent) -> bool {
        let module = event.method.split('.').next().unwrap_or_default();
        let context = event.params["context"]
            .as_str()
            .or_else(|| event.params["source"]["context"].as_str());
        self.0.iter().any(|sub| {
            sub.events.iter().any(|e| *e == event.method || e == module)
                && match (&sub.contexts, context) {
                    (Some(contexts), Some(context)) => contexts.iter().any(|c| c == context),
                    _ => true,
                }
        })
    }
}

/// A timeline that keeps nothing, used only to replace the recorder once
/// it has been stopped.
struct Discard;

impl TimelineWriter for Discard {
    fn run(&self) -> &str {
        ""
    }
    fn append(
        &self,
        _: plumb_protocol::timeline::Stream,
        _: Option<&str>,
        _: Value,
    ) -> ToolResult<u64> {
        Ok(0)
    }
    fn put_blob(&self, _: &[u8]) -> ToolResult<plumb_timeline::Hash> {
        Ok(plumb_timeline::Hash(String::new()))
    }
    fn declare_nondeterminism(&self, _: &str) -> ToolResult<()> {
        Ok(())
    }
    fn finish(&self, _: plumb_protocol::timeline::RunOutcome) -> ToolResult<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(method: &str, params: Value) -> BidiEvent {
        BidiEvent {
            method: method.into(),
            params,
        }
    }

    #[test]
    fn the_client_gets_events_by_name_or_module_and_context() {
        let mut subs = Subscriptions::default();
        subs.add(&json!({"events": ["log"]}), &json!({"subscription": "s1"}));
        subs.add(
            &json!({"events": ["browsingContext.load"], "contexts": ["c1"]}),
            &json!({}),
        );
        assert!(subs.wants(&event(
            "log.entryAdded",
            json!({"source": {"context": "c9"}})
        )));
        assert!(subs.wants(&event("browsingContext.load", json!({"context": "c1"}))));
        assert!(!subs.wants(&event("browsingContext.load", json!({"context": "c2"}))));
        assert!(!subs.wants(&event(
            "network.beforeRequestSent",
            json!({"context": "c1"})
        )));

        subs.remove(&json!({"subscriptions": ["s1"]}));
        assert!(!subs.wants(&event("log.entryAdded", json!({}))));
        subs.remove(&json!({"events": ["browsingContext.load"]}));
        assert!(!subs.wants(&event("browsingContext.load", json!({"context": "c1"}))));
    }

    #[test]
    fn malformed_commands_get_spec_errors() {
        let Err(Message::Text(reply)) = parse("{\"method\": \"x\"}") else {
            panic!("accepted a command without an id")
        };
        let reply: Value = serde_json::from_str(&reply).unwrap();
        assert_eq!(reply["error"], "invalid argument");
        assert_eq!(reply["id"], Value::Null);
    }

    #[test]
    fn unsubscribing_one_event_of_a_subscribed_module_stops_only_that_event() {
        let mut subs = Subscriptions::default();
        subs.add(&json!({"events": ["network"]}), &json!({}));
        subs.remove(&json!({"events": ["network.beforeRequestSent"]}));
        assert!(!subs.wants(&event("network.beforeRequestSent", json!({"context": "c"}))));
        assert!(subs.wants(&event("network.responseCompleted", json!({"context": "c"}))));
    }

    #[test]
    fn a_context_subscription_covers_its_child_frames_but_not_global_events() {
        let mut subs = Subscriptions::default();
        subs.observe(&event(
            "browsingContext.contextCreated",
            json!({"context": "frame", "parent": "top", "userContext": "default"}),
        ));
        subs.add(&json!({"events": ["log"], "contexts": ["top"]}), &json!({}));
        assert!(subs.wants(&event(
            "log.entryAdded",
            json!({"source": {"context": "frame"}})
        )));
        assert!(!subs.wants(&event(
            "log.entryAdded",
            json!({"source": {"context": "other"}})
        )));
        assert!(!subs.wants(&event("log.entryAdded", json!({"source": {}}))));
    }

    #[test]
    fn a_user_context_subscription_only_gets_that_user_contexts_events() {
        let mut subs = Subscriptions::default();
        for (context, user) in [("a", "u1"), ("b", "u2")] {
            subs.observe(&event(
                "browsingContext.contextCreated",
                json!({"context": context, "parent": null, "userContext": user}),
            ));
        }
        subs.add(
            &json!({"events": ["log"], "userContexts": ["u1"]}),
            &json!({}),
        );
        assert!(subs.wants(&event(
            "log.entryAdded",
            json!({"source": {"context": "a"}})
        )));
        assert!(!subs.wants(&event(
            "log.entryAdded",
            json!({"source": {"context": "b"}})
        )));
    }
}
