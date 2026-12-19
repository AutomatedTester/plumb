//! Records what the browser does into a run's timeline.
//!
//! A [`Recorder`] turns BiDi network and log events into timeline events as
//! they arrive, and stores frames it is handed as content-addressed blobs.
//!
//! | BiDi event | Stream | Body |
//! | --- | --- | --- |
//! | `network.beforeRequestSent` | network | `{phase: "request", request, method, url}` |
//! | `network.responseCompleted` | network | `{phase: "response", request, method, url, status, mime_type}` |
//! | `network.fetchError` | network | `{phase: "error", request, method, url, error}` |
//! | `log.entryAdded` | log | `{level, text, source}` (`source` is `console` or `javascript`) |
//!
//! Frames are `{blob, media_type: "image/png"}` on the frame stream. Every
//! event carries the cause set with [`Recorder::set_cause`], if any.

use std::sync::{Arc, Mutex};

use plumb_protocol::{
    timeline::Stream,
    tool::{ToolError, ToolResult},
};
use plumb_timeline::TimelineWriter;
use serde_json::{json, Value};
use tokio::{
    sync::{broadcast, oneshot},
    task::JoinHandle,
};

use crate::bidi::{BidiClient, BidiEvent};

/// The BiDi events a recorder needs. Subscribe to them with
/// [`subscribe`] after handing the event stream to [`Recorder::start`].
pub const EVENTS: [&str; 4] = [
    "network.beforeRequestSent",
    "network.responseCompleted",
    "network.fetchError",
    "log.entryAdded",
];

/// Asks the remote end to send [`EVENTS`] for one browsing context.
pub async fn subscribe(bidi: &BidiClient, context: &str) -> ToolResult<()> {
    bidi.command(
        "session.subscribe",
        json!({"events": EVENTS, "contexts": [context]}),
    )
    .await?;
    Ok(())
}

struct Shared {
    writer: Arc<dyn TimelineWriter>,
    cause: Mutex<Option<String>>,
    failure: Mutex<Option<ToolError>>,
}

impl std::fmt::Debug for Shared {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Shared")
            .field("run", &self.writer.run())
            .field("cause", &self.cause)
            .finish_non_exhaustive()
    }
}

impl Shared {
    fn append(&self, stream: Stream, body: Value) -> ToolResult<u64> {
        let cause = self.cause.lock().unwrap_or_else(|e| e.into_inner()).clone();
        self.writer.append(stream, cause.as_deref(), body)
    }

    /// Keeps the first failure for [`Recorder::stop`] to report.
    fn fail(&self, error: ToolError) {
        self.failure
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get_or_insert(error);
    }

    fn record(&self, event: &BidiEvent) {
        let Some((stream, body)) = to_timeline(event) else {
            return;
        };
        if let Err(e) = self.append(stream, body) {
            self.fail(e);
        }
    }
}

/// Writes browser events into a timeline until stopped.
///
/// The cause is read when an event is written, which is as soon as the
/// recorder's task sees it.
#[derive(Debug)]
pub struct Recorder {
    shared: Arc<Shared>,
    stop: oneshot::Sender<()>,
    task: JoinHandle<()>,
}

impl Recorder {
    /// Starts recording from `events`. Take the receiver before asking the
    /// remote end to send events, so none are missed.
    pub fn start(
        mut events: broadcast::Receiver<BidiEvent>,
        writer: Arc<dyn TimelineWriter>,
    ) -> Self {
        let shared = Arc::new(Shared {
            writer,
            cause: Mutex::new(None),
            failure: Mutex::new(None),
        });
        let (stop, mut stopped) = oneshot::channel();
        let task = {
            let shared = Arc::clone(&shared);
            tokio::spawn(async move {
                loop {
                    tokio::select! {
                        biased;
                        received = events.recv() => match received {
                            Ok(event) => shared.record(&event),
                            Err(broadcast::error::RecvError::Lagged(n)) => shared.fail(
                                ToolError::Internal(format!("the recorder missed {n} browser events")),
                            ),
                            Err(broadcast::error::RecvError::Closed) => break,
                        },
                        _ = &mut stopped => {
                            while let Ok(event) = events.try_recv() {
                                shared.record(&event);
                            }
                            break;
                        }
                    }
                }
            })
        };
        Self { shared, stop, task }
    }

    /// Attributes every following event to this action, or to none.
    pub async fn set_cause(&self, cause: Option<String>) {
        *self.shared.cause.lock().unwrap_or_else(|e| e.into_inner()) = cause;
    }

    /// Stores a PNG frame and appends it to the frame stream.
    pub async fn frame(&self, png: &[u8]) -> ToolResult<u64> {
        let hash = self.shared.writer.put_blob(png)?;
        self.shared.append(
            Stream::Frame,
            json!({"blob": hash.0, "media_type": "image/png"}),
        )
    }

    /// Records every event already received, then stops. Returns the first
    /// failure to write, if any.
    pub async fn stop(self) -> ToolResult<()> {
        let _ = self.stop.send(());
        self.task
            .await
            .map_err(|e| ToolError::Internal(format!("the recorder failed: {e}")))?;
        match self
            .shared
            .failure
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
        {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }
}

/// Maps one BiDi event to a timeline stream and body, or `None` for events
/// the recorder does not keep.
fn to_timeline(event: &BidiEvent) -> Option<(Stream, Value)> {
    let p = &event.params;
    let request = &p["request"];
    let network = |phase: &str| {
        json!({
            "phase": phase,
            "request": request["request"],
            "method": request["method"],
            "url": request["url"],
        })
    };
    let body = match event.method.as_str() {
        "network.beforeRequestSent" => (Stream::Network, network("request")),
        "network.responseCompleted" => {
            let mut body = network("response");
            body["status"] = p["response"]["status"].clone();
            body["mime_type"] = p["response"]["mimeType"].clone();
            (Stream::Network, body)
        }
        "network.fetchError" => {
            let mut body = network("error");
            body["error"] = p["errorText"].clone();
            (Stream::Network, body)
        }
        "log.entryAdded" => (
            Stream::Log,
            json!({"level": p["level"], "text": p["text"], "source": p["type"]}),
        ),
        _ => return None,
    };
    Some(body)
}
