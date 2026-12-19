//! The daemon's protocol front: JSON-RPC 2.0 over WebSocket.
//!
//! [`serve`] owns the transport, request parsing, params validation against
//! the spec, and error shaping. What each method does is up to a
//! [`Dispatch`] implementation: [`Daemon`] in front of an
//! [`engine::Engine`], or [`mock::Mock`] for building clients. Keeping the
//! two apart means every client sees the same errors whichever dispatcher
//! answers.
//!
//! Each connection serves its requests concurrently, so a long `test.run`
//! does not hold up a `timeline.query`. Calls on one session still run one
//! at a time. Closing a connection cancels every call it has in flight.

pub mod bound;
mod daemon;
pub mod engine;
pub mod mock;

pub use daemon::Daemon;

use std::sync::Arc;

use async_trait::async_trait;
use futures_util::{SinkExt, StreamExt};
use plumb_protocol::{
    protocol::{Error, ErrorKind, Method, NextCall, Request, Response},
    validate::{errors, Schema},
};
use serde_json::Value;
use tokio::{
    net::{TcpListener, TcpStream},
    sync::mpsc,
    task::JoinSet,
};
use tokio_tungstenite::tungstenite::Message;

/// Answers one method call. Params have already been checked against the
/// method's schema definition.
#[async_trait]
pub trait Dispatch: Send + Sync + 'static {
    async fn call(&self, method: Method, params: Value) -> Result<Value, Error>;
}

/// Accepts WebSocket connections until the listener fails. Each connection
/// is served on its own task.
pub async fn serve(listener: TcpListener, dispatch: Arc<dyn Dispatch>) -> std::io::Result<()> {
    loop {
        let (stream, _) = listener.accept().await?;
        tokio::spawn(connection(stream, dispatch.clone()));
    }
}

async fn connection(stream: TcpStream, dispatch: Arc<dyn Dispatch>) {
    let Ok(socket) = tokio_tungstenite::accept_async(stream).await else {
        return;
    };
    let (mut sink, mut source) = socket.split();
    let (replies, mut outbox) = mpsc::unbounded_channel::<String>();
    let writer = tokio::spawn(async move {
        while let Some(json) = outbox.recv().await {
            if sink.send(Message::Text(json.into())).await.is_err() {
                break;
            }
        }
    });

    let mut calls = JoinSet::new();
    loop {
        tokio::select! {
            message = source.next() => {
                let text = match message {
                    Some(Ok(Message::Text(text))) => text,
                    Some(Ok(Message::Close(_))) | Some(Err(_)) | None => break,
                    Some(Ok(_)) => continue,
                };
                let dispatch = dispatch.clone();
                let replies = replies.clone();
                calls.spawn(async move {
                    let reply = handle(&text, dispatch.as_ref()).await;
                    let json = serde_json::to_string(&reply).expect("responses always serialize");
                    let _ = replies.send(json);
                });
            }
            Some(_) = calls.join_next(), if !calls.is_empty() => {}
        }
    }
    // The client is gone: nobody is left to read these replies.
    calls.shutdown().await;
    drop(replies);
    writer.abort();
}

/// Turns one request text into one response. Public so other transports
/// (a Unix socket, stdio for agents) can reuse it.
pub async fn handle(text: &str, dispatch: &dyn Dispatch) -> Response {
    let value: Value = match serde_json::from_str(text) {
        Ok(v) => v,
        Err(e) => {
            return Response::err(
                None,
                Error::new(ErrorKind::ParseError, format!("not JSON: {e}")),
            )
        }
    };
    let id = value.get("id").and_then(Value::as_u64);

    if let Some(name) = value.get("method").and_then(Value::as_str) {
        if serde_json::from_value::<Method>(Value::from(name)).is_err() {
            let next = Method::ALL
                .iter()
                .map(|&method| NextCall {
                    method,
                    params: None,
                })
                .collect();
            let error = Error::new(
                ErrorKind::MethodNotFound,
                format!("no method named {name:?}"),
            )
            .with_next(next);
            return Response::err(id, error);
        }
    }

    let request: Request = match serde_json::from_value(value) {
        Ok(r) => r,
        Err(e) => {
            return Response::err(
                id,
                Error::new(
                    ErrorKind::InvalidRequest,
                    format!("not a JSON-RPC request: {e}"),
                ),
            )
        }
    };
    let params = request
        .params
        .unwrap_or_else(|| Value::Object(Default::default()));
    if let Some(def) = request.method.params_def() {
        let problems = errors(Schema::Protocol, def, &params);
        if !problems.is_empty() {
            let message = format!(
                "invalid params for {}: {}",
                request.method.as_str(),
                problems.join("; ")
            );
            return Response::err(
                Some(request.id),
                Error::new(ErrorKind::InvalidParams, message),
            );
        }
    }

    match dispatch.call(request.method, params).await {
        Ok(result) => Response::ok(request.id, result),
        Err(error) => Response::err(Some(request.id), error),
    }
}
