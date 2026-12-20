//! The endpoint's classic WebDriver side.
//!
//! WebdriverIO and most other clients create their session over classic
//! WebDriver HTTP with `webSocketUrl: true`, then open the BiDi socket that
//! the new session names, and keep sending some commands over HTTP. Plumb
//! starts a chromedriver and Chrome for each such session, passes every
//! HTTP request and BiDi message through, hands the client a
//! `webSocketUrl` that points back at Plumb, and records the session:
//!
//! - each HTTP command is an action event,
//!   `{source: "webdriver", id, method, path, body}`, and its response
//!   another, `{source: "webdriver", reply_to, status}`, with cause
//!   `webdriver-<id>`;
//! - each BiDi command on the client's socket and its reply, as in
//!   [`crate::endpoint`];
//! - network and log events, through Plumb's own BiDi connection to the
//!   session (chromedriver sends each connection only the events it
//!   subscribed to, so nothing leaks to the client);
//! - a frame after each HTTP or BiDi command that changes what is on
//!   screen, before the response goes back.

use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex,
    },
    time::Duration,
};

use bytes::Bytes;
use futures_util::{SinkExt, StreamExt};
use http_body_util::{BodyExt, Full};
use hyper::{body::Incoming, header, Method, Request, Response, StatusCode};
use hyper_util::{
    client::legacy::{connect::HttpConnector, Client},
    rt::TokioExecutor,
};
use plumb_protocol::tool::ToolResult;
use serde_json::{json, Value};
use tokio::{process::Child, time::timeout};
use tokio_tungstenite::tungstenite::Message;

use crate::{
    bidi::BidiClient,
    chromium::{internal, start_chromedriver, BrowserGuard, LaunchOptions},
    endpoint::{Socket, Timelines},
    record::{self, Recorder},
};

/// HTTP commands after whose success the endpoint records a frame.
const CHANGES_SCREEN: [&str; 6] = [
    "/url", "/back", "/forward", "/refresh", "/click", "/actions",
];
/// BiDi commands after whose success the endpoint records a frame.
const BIDI_CHANGES_SCREEN: [&str; 4] = [
    "browsingContext.navigate",
    "browsingContext.reload",
    "browsingContext.traverseHistory",
    "input.performActions",
];
/// How long a frame may take; an open dialog can stall a screenshot.
const FRAME: Duration = Duration::from_secs(5);

pub(crate) type Body = Full<Bytes>;

/// Classic sessions by id, and how to start new ones.
pub(crate) struct Classic {
    options: LaunchOptions,
    timelines: Timelines,
    finished: tokio::sync::mpsc::UnboundedSender<ToolResult<()>>,
    http: Client<HttpConnector, Body>,
    sessions: Mutex<HashMap<String, Arc<Session>>>,
}

/// One classic session and the Chrome behind it.
struct Session {
    port: u16,
    recorder: Arc<Recorder>,
    next_id: AtomicU64,
    /// Plumb's own BiDi connection, for recording.
    _bidi: BidiClient,
    // Field order matters: Chrome is stopped before chromedriver.
    browser: Mutex<BrowserGuard>,
    driver: tokio::sync::Mutex<Child>,
}

pub(crate) fn json_response(status: StatusCode, value: Value) -> Response<Body> {
    Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, "application/json; charset=utf-8")
        .header(header::CACHE_CONTROL, "no-cache")
        .body(Full::new(Bytes::from(value.to_string())))
        .expect("a valid response")
}

/// A WebDriver error response.
fn error(status: StatusCode, error: &str, message: &str) -> Response<Body> {
    json_response(
        status,
        json!({"value": {"error": error, "message": message, "stacktrace": ""}}),
    )
}

/// The session id in `/session/<id>[/...]`.
pub(crate) fn session_id(path: &str) -> Option<&str> {
    path.strip_prefix("/session/")?
        .split('/')
        .next()
        .filter(|id| !id.is_empty())
}

impl Classic {
    pub(crate) fn new(
        options: LaunchOptions,
        timelines: Timelines,
        finished: tokio::sync::mpsc::UnboundedSender<ToolResult<()>>,
    ) -> Self {
        Self {
            options,
            timelines,
            finished,
            http: Client::builder(TokioExecutor::new()).build_http(),
            sessions: Mutex::new(HashMap::new()),
        }
    }

    fn session(&self, id: &str) -> Option<Arc<Session>> {
        self.sessions
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(id)
            .cloned()
    }

    /// Answers one classic HTTP request.
    pub(crate) async fn handle(&self, request: Request<Incoming>) -> Response<Body> {
        let method = request.method().clone();
        let path = request.uri().path().to_owned();
        let host = request
            .headers()
            .get(header::HOST)
            .and_then(|h| h.to_str().ok())
            .map(str::to_owned);
        let body = match request.into_body().collect().await {
            Ok(body) => body.to_bytes(),
            Err(e) => return error(StatusCode::BAD_REQUEST, "invalid argument", &e.to_string()),
        };
        match (&method, path.as_str()) {
            (&Method::GET, "/status") => json_response(
                StatusCode::OK,
                json!({"value": {"ready": true, "message": "Plumb starts a browser for each new session"}}),
            ),
            (&Method::POST, "/session") => match self.new_session(&body, host.as_deref()).await {
                Ok(response) => response,
                Err(e) => error(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "session not created",
                    &e.to_string(),
                ),
            },
            _ => {
                match session_id(&path).and_then(|id| self.session(id).map(|s| (id.to_owned(), s)))
                {
                    Some((id, session)) => self.command(&id, &session, method, &path, body).await,
                    None => error(
                        StatusCode::NOT_FOUND,
                        "invalid session id",
                        "no such session",
                    ),
                }
            }
        }
    }

    /// Sends a request to a session's chromedriver and returns its status
    /// and JSON body.
    async fn forward(
        &self,
        port: u16,
        method: Method,
        path: &str,
        body: Bytes,
    ) -> ToolResult<(StatusCode, Value)> {
        let request = Request::builder()
            .method(method)
            .uri(format!("http://127.0.0.1:{port}{path}"))
            .header(header::CONTENT_TYPE, "application/json; charset=utf-8")
            .body(Full::new(body))
            .map_err(internal)?;
        let response = self.http.request(request).await.map_err(internal)?;
        let status = response.status();
        let bytes = response
            .into_body()
            .collect()
            .await
            .map_err(internal)?
            .to_bytes();
        let value = if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes).map_err(internal)?
        };
        Ok((status, value))
    }

    async fn new_session(&self, body: &Bytes, host: Option<&str>) -> ToolResult<Response<Body>> {
        let mut request: Value = match serde_json::from_slice(body) {
            Ok(value @ Value::Object(_)) => value,
            _ => {
                return Ok(error(
                    StatusCode::BAD_REQUEST,
                    "invalid argument",
                    "the new session request must be a JSON object",
                ))
            }
        };
        let caps = &mut request["capabilities"];
        let wants_bidi = caps["alwaysMatch"]["webSocketUrl"] == true
            || caps["firstMatch"]
                .as_array()
                .is_some_and(|all| all.iter().any(|c| c["webSocketUrl"] == true));
        self.options.apply(caps);
        // Plumb records over BiDi whether or not the client asked for it.
        caps["alwaysMatch"]["webSocketUrl"] = json!(true);

        let writer = (self.timelines)()?;
        writer.declare_nondeterminism("wall-clock")?;
        writer.declare_nondeterminism("no-probe")?;
        let (driver, port) = start_chromedriver(&self.options.chromedriver).await?;
        let (status, mut value) = self
            .forward(
                port,
                Method::POST,
                "/session",
                Bytes::from(request.to_string()),
            )
            .await?;
        if status != StatusCode::OK {
            return Ok(json_response(status, value));
        }
        let created = &mut value["value"];
        let browser = BrowserGuard::from_session(created);
        let id = created["sessionId"]
            .as_str()
            .ok_or_else(|| internal(format!("chromedriver returned no session id: {created}")))?
            .to_owned();
        let upstream = created["capabilities"]["webSocketUrl"]
            .as_str()
            .ok_or_else(|| internal("chromedriver returned no webSocketUrl"))?
            .to_owned();
        let bidi = BidiClient::connect(&upstream).await?;
        let recorder = Arc::new(Recorder::start(bidi.events(), writer));
        record::subscribe_everywhere(&bidi).await?;

        let wd = cause(0);
        recorder.set_cause(Some(wd.clone())).await;
        recorder
            .action(
                json!({"source": "webdriver", "id": 0, "method": "POST", "path": "/session",
                           "body": serde_json::from_slice::<Value>(body).unwrap_or(Value::Null)}),
            )
            .await?;
        recorder
            .action_caused_by(
                json!({"source": "webdriver", "reply_to": 0, "status": 200}),
                Some(wd),
            )
            .await?;

        if wants_bidi {
            let host = host.map_or_else(|| "127.0.0.1".to_owned(), str::to_owned);
            created["capabilities"]["webSocketUrl"] = json!(format!("ws://{host}/session/{id}"));
        } else if let Some(caps) = created["capabilities"].as_object_mut() {
            caps.remove("webSocketUrl");
        }
        self.sessions
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(
                id,
                Arc::new(Session {
                    port,
                    recorder,
                    next_id: AtomicU64::new(1),
                    _bidi: bidi,
                    browser: Mutex::new(browser),
                    driver: tokio::sync::Mutex::new(driver),
                }),
            );
        Ok(json_response(StatusCode::OK, value))
    }

    async fn command(
        &self,
        id: &str,
        session: &Session,
        method: Method,
        path: &str,
        body: Bytes,
    ) -> Response<Body> {
        let n = session.next_id.fetch_add(1, Ordering::Relaxed);
        let caused = cause(n);
        session.recorder.set_cause(Some(caused.clone())).await;
        let _ = session
            .recorder
            .action(json!({
                "source": "webdriver", "id": n, "method": method.as_str(), "path": path,
                "body": serde_json::from_slice::<Value>(&body).unwrap_or(Value::Null),
            }))
            .await;
        let deleting =
            method == Method::DELETE && path.trim_end_matches('/') == format!("/session/{id}");
        let result = self.forward(session.port, method.clone(), path, body).await;
        let status = result.as_ref().map_or(StatusCode::BAD_GATEWAY, |(s, _)| *s);
        let _ = session
            .recorder
            .action_caused_by(
                json!({"source": "webdriver", "reply_to": n, "status": status.as_u16()}),
                Some(caused.clone()),
            )
            .await;

        if status.is_success()
            && method == Method::POST
            && CHANGES_SCREEN.iter().any(|end| path.ends_with(end))
        {
            self.frame(id, session, caused).await;
        }
        if deleting {
            self.end(id, status.is_success()).await;
        }
        match result {
            Ok((status, value)) => json_response(status, value),
            Err(e) => error(StatusCode::BAD_GATEWAY, "unknown error", &e.to_string()),
        }
    }

    /// Records a frame through classic `screenshot`, bounded in time.
    async fn frame(&self, id: &str, session: &Session, cause: String) {
        let path = format!("/session/{id}/screenshot");
        let Ok(Ok((StatusCode::OK, shot))) = timeout(
            FRAME,
            self.forward(session.port, Method::GET, &path, Bytes::new()),
        )
        .await
        else {
            return;
        };
        let png = shot["value"].as_str().and_then(|data| {
            use base64::Engine as _;
            base64::engine::general_purpose::STANDARD.decode(data).ok()
        });
        if let Some(png) = png {
            let _ = session.recorder.frame_caused_by(&png, Some(cause)).await;
        }
    }

    /// Finishes a deleted session's recording and stops its chromedriver.
    async fn end(&self, id: &str, deleted: bool) {
        let Some(session) = self
            .sessions
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(id)
        else {
            return;
        };
        if deleted {
            session
                .browser
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .disarm();
        }
        let _ = session.driver.lock().await.kill().await;
        let _ = self.finished.send(session.recorder.stop().await);
    }

    /// Passes a client's BiDi socket for a classic session through to
    /// chromedriver, recording commands and replies.
    pub(crate) async fn bidi(&self, id: &str, client: Socket) {
        let Some(session) = self.session(id) else {
            return;
        };
        let url = format!("ws://127.0.0.1:{}/session/{id}", session.port);
        let Ok((upstream, _)) = tokio_tungstenite::connect_async(&url).await else {
            return;
        };
        let (mut up_sink, mut up_stream) = upstream.split();
        let (mut client_sink, mut client_stream) = client.split();
        let recorder = Arc::clone(&session.recorder);
        // Commands sent and not yet answered that change the screen.
        let changing = Mutex::new(std::collections::HashSet::<u64>::new());
        let to_browser = async {
            while let Some(Ok(message)) = client_stream.next().await {
                if let Message::Text(text) = &message {
                    if let Ok(command) = serde_json::from_str::<Value>(text) {
                        if let (Some(n), Some(method)) =
                            (command["id"].as_u64(), command["method"].as_str())
                        {
                            if BIDI_CHANGES_SCREEN.contains(&method) {
                                changing.lock().unwrap_or_else(|e| e.into_inner()).insert(n);
                            }
                            recorder.set_cause(Some(bidi_cause(n))).await;
                            let _ = recorder
                                .action(json!({"source": "bidi", "command": method, "id": n, "params": command["params"]}))
                                .await;
                        }
                    }
                }
                let closing = matches!(message, Message::Close(_));
                if up_sink.send(message).await.is_err() || closing {
                    break;
                }
            }
        };
        let to_client = async {
            while let Some(Ok(message)) = up_stream.next().await {
                if let Message::Text(text) = &message {
                    if let Ok(reply) = serde_json::from_str::<Value>(text) {
                        if let Some(n) = reply["id"].as_u64() {
                            let mut body = json!({"source": "bidi", "reply_to": n, "ok": reply["type"] == "success"});
                            if reply["type"] == "error" {
                                body["error"] = reply["error"].clone();
                                body["message"] = reply["message"].clone();
                            }
                            let _ = recorder.action_caused_by(body, Some(bidi_cause(n))).await;
                            let changed = changing
                                .lock()
                                .unwrap_or_else(|e| e.into_inner())
                                .remove(&n);
                            if changed && reply["type"] == "success" {
                                // Before the reply, so the client cannot
                                // end the session first.
                                self.frame(id, &session, bidi_cause(n)).await;
                            }
                        }
                    }
                }
                let closing = matches!(message, Message::Close(_));
                if client_sink.send(message).await.is_err() || closing {
                    break;
                }
            }
        };
        tokio::select! {
            () = to_browser => {}
            () = to_client => {}
        }
    }
}

fn cause(n: u64) -> String {
    format!("webdriver-{n}")
}

fn bidi_cause(n: u64) -> String {
    format!("bidi-{n}")
}
