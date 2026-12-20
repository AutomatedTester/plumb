//! A WebDriver BiDi client over WebSocket.
//!
//! [`BidiClient`] sends commands, matches each reply to its command by id
//! (replies may arrive in any order), and fans events out to every
//! subscriber. It knows nothing about Chromium: any BiDi remote end works.

use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex,
    },
};

use futures_util::{SinkExt, StreamExt};
use plumb_protocol::tool::ToolError;
use serde_json::{json, Value};
use tokio::{
    sync::{broadcast, mpsc, oneshot, watch},
    task::JoinHandle,
};
use tokio_tungstenite::tungstenite::Message;

/// How many events a slow subscriber may fall behind before it misses some.
const EVENT_BUFFER: usize = 4096;

/// An event the remote end sent, such as `log.entryAdded`.
#[derive(Debug, Clone, PartialEq)]
pub struct BidiEvent {
    pub method: String,
    pub params: Value,
}

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum BidiError {
    /// The socket could not be opened, or failed while in use.
    #[error("BiDi transport failed: {0}")]
    Transport(String),
    /// The remote end answered the command with an error.
    #[error("BiDi command {method} failed with {error}: {message}")]
    Command {
        method: String,
        error: String,
        message: String,
    },
    /// The connection closed before the reply arrived.
    #[error("the BiDi connection closed")]
    Closed,
    /// The remote end sent something that is not BiDi.
    #[error("unexpected BiDi message: {0}")]
    Protocol(String),
}

impl From<BidiError> for ToolError {
    fn from(e: BidiError) -> Self {
        ToolError::Internal(e.to_string())
    }
}

type Reply = Result<Value, BidiError>;

/// Commands sent and not yet answered. Once the connection closes, `open`
/// is false and every new command fails at once.
#[derive(Debug)]
struct Pending {
    open: bool,
    waiting: HashMap<u64, (String, oneshot::Sender<Reply>)>,
}

impl Pending {
    fn close(&mut self) {
        self.open = false;
        for (_, (_, tx)) in self.waiting.drain() {
            let _ = tx.send(Err(BidiError::Closed));
        }
    }
}

/// One BiDi connection. Dropping it sends a Close frame and stops reading.
///
/// Commands wait as long as the remote end takes to answer. Wrap a call in
/// `tokio::time::timeout` to bound it; a cancelled call cleans up after
/// itself.
#[derive(Debug)]
pub struct BidiClient {
    next_id: AtomicU64,
    pending: Arc<Mutex<Pending>>,
    outgoing: mpsc::UnboundedSender<Message>,
    events: broadcast::Sender<BidiEvent>,
    taps: Arc<Mutex<Vec<Tap>>>,
    reader: JoinHandle<()>,
    closed: watch::Receiver<bool>,
}

impl Drop for BidiClient {
    fn drop(&mut self) {
        // The writer sends this, then ends when `outgoing` is dropped.
        let _ = self.outgoing.send(Message::Close(None));
        self.reader.abort();
    }
}

/// A filtered, unbounded copy of the event stream: see
/// [`BidiClient::events_where`].
type Tap = (Keep, mpsc::UnboundedSender<BidiEvent>);

/// Which events a tap keeps.
struct Keep(Box<dyn Fn(&BidiEvent) -> bool + Send + Sync>);

impl std::fmt::Debug for Keep {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Keep(..)")
    }
}

/// Forgets a command's entry if its caller stops waiting for the reply.
struct Forget<'a> {
    pending: &'a Mutex<Pending>,
    id: u64,
}

impl Drop for Forget<'_> {
    fn drop(&mut self) {
        lock(self.pending).waiting.remove(&self.id);
    }
}

impl BidiClient {
    /// Opens a WebSocket to a BiDi remote end, such as
    /// `ws://127.0.0.1:9515/session`.
    pub async fn connect(url: &str) -> Result<Self, BidiError> {
        let (socket, _) = tokio_tungstenite::connect_async(url)
            .await
            .map_err(|e| BidiError::Transport(format!("{url}: {e}")))?;
        let (mut sink, mut stream) = socket.split();
        let pending = Arc::new(Mutex::new(Pending {
            open: true,
            waiting: HashMap::new(),
        }));
        let (events, _) = broadcast::channel(EVENT_BUFFER);
        let taps: Arc<Mutex<Vec<Tap>>> = Arc::new(Mutex::new(Vec::new()));
        let (outgoing, mut queue) = mpsc::unbounded_channel::<Message>();
        let (close, closed) = watch::channel(false);
        let close = Arc::new(close);

        {
            let pending = Arc::clone(&pending);
            let close = Arc::clone(&close);
            tokio::spawn(async move {
                while let Some(message) = queue.recv().await {
                    let closing = matches!(message, Message::Close(_));
                    if sink.send(message).await.is_err() || closing {
                        break;
                    }
                }
                let _ = sink.close().await;
                // Whatever was queued or in flight will never be answered.
                lock(&pending).close();
                close.send_replace(true);
            });
        }

        let reader = {
            let pending = Arc::clone(&pending);
            let events = events.clone();
            let taps = Arc::clone(&taps);
            tokio::spawn(async move {
                while let Some(Ok(message)) = stream.next().await {
                    let text = match message {
                        Message::Text(text) => text,
                        Message::Close(_) => break,
                        _ => continue,
                    };
                    let Ok(value) = serde_json::from_str::<Value>(&text) else {
                        continue;
                    };
                    dispatch(value, &pending, &events, &taps);
                }
                // Ending the taps tells their readers the connection closed.
                taps.lock().unwrap_or_else(|e| e.into_inner()).clear();
                lock(&pending).close();
                close.send_replace(true);
            })
        };

        Ok(Self {
            next_id: AtomicU64::new(1),
            pending,
            outgoing,
            events,
            taps,
            reader,
            closed,
        })
    }

    /// Sends a command and waits for its reply's `result`.
    pub async fn command(&self, method: &str, params: Value) -> Result<Value, BidiError> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        {
            let mut pending = lock(&self.pending);
            if !pending.open {
                return Err(BidiError::Closed);
            }
            pending.waiting.insert(id, (method.to_owned(), tx));
        }
        let _forget = Forget {
            pending: &self.pending,
            id,
        };
        let text = json!({"id": id, "method": method, "params": params}).to_string();
        if self.outgoing.send(Message::Text(text.into())).is_err() {
            return Err(BidiError::Closed);
        }
        rx.await.unwrap_or(Err(BidiError::Closed))
    }

    /// Sends a command without waiting for, or keeping, its reply: for
    /// clean-up where nobody is left to wait, such as in `Drop`.
    pub fn send_and_forget(&self, method: &str, params: Value) {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let text = json!({"id": id, "method": method, "params": params}).to_string();
        let _ = self.outgoing.send(Message::Text(text.into()));
    }

    /// Resolves once the connection has closed, for whatever reason.
    pub async fn closed(&self) {
        let mut closed = self.closed.clone();
        let _ = closed.wait_for(|closed| *closed).await;
    }

    /// Every event sent after this call.
    pub fn events(&self) -> broadcast::Receiver<BidiEvent> {
        self.events.subscribe()
    }

    /// Every event sent after this call that `keep` accepts, on a queue of
    /// its own that never drops any, however busy the connection. An event
    /// is queued before the reply to any command the remote end answered
    /// after sending it, so a command's reply is a barrier: everything sent
    /// before it is already in the queue. The queue ends when the
    /// connection closes.
    /// Dropping the receiver removes the queue.
    pub fn events_where(
        &self,
        keep: impl Fn(&BidiEvent) -> bool + Send + Sync + 'static,
    ) -> mpsc::UnboundedReceiver<BidiEvent> {
        let (tx, rx) = mpsc::unbounded_channel();
        self.taps
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push((Keep(Box::new(keep)), tx));
        rx
    }
}

fn lock(pending: &Mutex<Pending>) -> std::sync::MutexGuard<'_, Pending> {
    // A panic while holding the lock leaves the map consistent, so keep going.
    pending.lock().unwrap_or_else(|e| e.into_inner())
}

/// Routes one message from the remote end: a reply to its waiting command,
/// an event to the subscribers. Anything else is ignored.
fn dispatch(
    message: Value,
    pending: &Mutex<Pending>,
    events: &broadcast::Sender<BidiEvent>,
    taps: &Mutex<Vec<Tap>>,
) {
    let kind = message["type"].as_str().unwrap_or_default();
    if kind == "event" {
        let Some(method) = message["method"].as_str() else {
            return;
        };
        let event = BidiEvent {
            method: method.to_owned(),
            params: message["params"].clone(),
        };
        taps.lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|(keep, tx)| {
                !tx.is_closed() && (!(keep.0)(&event) || tx.send(event.clone()).is_ok())
            });
        let _ = events.send(event);
        return;
    }
    let Some(id) = message["id"].as_u64() else {
        if kind == "error" {
            // The remote end could not tell which command this answers, so
            // fail every waiting command rather than leave one hanging.
            let what = format!(
                "{}: {} (reply has no id)",
                message["error"].as_str().unwrap_or("unknown error"),
                message["message"].as_str().unwrap_or_default()
            );
            for (_, (_, tx)) in lock(pending).waiting.drain() {
                let _ = tx.send(Err(BidiError::Protocol(what.clone())));
            }
        }
        return;
    };
    let Some((method, tx)) = lock(pending).waiting.remove(&id) else {
        return;
    };
    let reply = match kind {
        "success" => Ok(message["result"].clone()),
        "error" => Err(BidiError::Command {
            method,
            error: message["error"]
                .as_str()
                .unwrap_or("unknown error")
                .to_owned(),
            message: message["message"].as_str().unwrap_or_default().to_owned(),
        }),
        other => Err(BidiError::Protocol(format!(
            "reply {id} has type {other:?}"
        ))),
    };
    let _ = tx.send(reply);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tap_whose_queue_is_gone_is_dropped_even_if_nothing_matches_it() {
        let pending = Mutex::new(Pending {
            open: true,
            waiting: HashMap::new(),
        });
        let (events, _) = broadcast::channel(4);
        let taps: Mutex<Vec<Tap>> = Mutex::new(Vec::new());
        let (tx, rx) = mpsc::unbounded_channel();
        taps.lock()
            .unwrap()
            .push((Keep(Box::new(|e| e.method == "never.sent")), tx));
        drop(rx);
        dispatch(
            json!({"type": "event", "method": "log.entryAdded", "params": {}}),
            &pending,
            &events,
            &taps,
        );
        assert!(taps.lock().unwrap().is_empty());
    }
}
